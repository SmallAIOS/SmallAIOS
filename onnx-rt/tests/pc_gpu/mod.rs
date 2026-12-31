// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! `mv_panel` on the GPU of the PC that runs the test, through NVIDIA's
//! driver. It tests the layout, the launches and the arithmetic, neither the
//! machine code for the Orin nor our own way to launch it.

use std::ffi::{c_char, c_int, c_uint, c_void, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::ptr::null_mut;

use smallaios_onnx_rt::llm::DecoderError;
use smallaios_onnx_rt::model_loader::panels::{Launch, Launcher, MOST_ROWS};

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}
const RTLD_NOW: c_int = 2;

type LaunchKernel = unsafe extern "C" fn(
    *mut c_void,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    *mut c_void,
    *mut *mut c_void,
    *mut *mut c_void,
) -> c_int;

/// The weights in the GPU's memory, one vector and its results.
pub struct Gpu {
    kernel: *mut c_void,
    weights: u64,
    input: u64,
    output: u64,
    write: unsafe extern "C" fn(u64, *const c_void, usize) -> c_int,
    read: unsafe extern "C" fn(*mut c_void, u64, usize) -> c_int,
    launch: LaunchKernel,
    wait: unsafe extern "C" fn() -> c_int,
}

/// The longest vector of Granite 350M.
const MOST_COLS: usize = 2048;

/// A function of the driver, with the type that the caller expects.
///
/// # Safety
/// `F` is the function's type.
unsafe fn function<F: Copy>(library: *mut c_void, name: &str) -> F {
    let text = CString::new(name).unwrap();
    // SAFETY: the library is open and the name ends with a zero.
    let found = unsafe { dlsym(library, text.as_ptr()) };
    assert!(!found.is_null(), "no {name}");
    assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
    // SAFETY: the caller says so.
    unsafe { std::mem::transmute_copy(&found) }
}

fn good(result: c_int, what: &str) {
    assert_eq!(result, 0, "{what}");
}

impl Gpu {
    /// Load the kernels, and give the GPU the weights.
    pub fn new(kernels: &OsStr, copy: &[u8]) -> Self {
        let kernels = CString::new(kernels.as_bytes()).unwrap();
        // SAFETY: the types are those of NVIDIA's cuda.h, all pointers are to
        // memory that lives as long as the calls, and the sizes are its own.
        unsafe {
            let library = dlopen(c"libcuda.so.1".as_ptr(), RTLD_NOW);
            assert!(!library.is_null(), "no libcuda.so.1");
            let init: unsafe extern "C" fn(c_uint) -> c_int = function(library, "cuInit");
            let device: unsafe extern "C" fn(*mut c_int, c_int) -> c_int =
                function(library, "cuDeviceGet");
            let context: unsafe extern "C" fn(*mut *mut c_void, c_uint, c_int) -> c_int =
                function(library, "cuCtxCreate_v2");
            let load: unsafe extern "C" fn(*mut *mut c_void, *const c_char) -> c_int =
                function(library, "cuModuleLoad");
            let find: unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *const c_char) -> c_int =
                function(library, "cuModuleGetFunction");
            let allocate: unsafe extern "C" fn(*mut u64, usize) -> c_int =
                function(library, "cuMemAlloc_v2");

            let (mut number, mut own) = (0, null_mut());
            let (mut module, mut kernel) = (null_mut(), null_mut());
            good(init(0), "cuInit");
            good(device(&mut number, 0), "cuDeviceGet");
            good(context(&mut own, 0, number), "cuCtxCreate");
            good(load(&mut module, kernels.as_ptr()), "cuModuleLoad");
            good(
                find(&mut kernel, module, c"mv_panel".as_ptr()),
                "no mv_panel",
            );
            let memory = |bytes| {
                let mut address = 0;
                good(allocate(&mut address, bytes), "cuMemAlloc");
                address
            };
            let gpu = Self {
                kernel,
                weights: memory(copy.len()),
                input: memory(MOST_COLS * 4),
                output: memory(MOST_ROWS * 4),
                write: function(library, "cuMemcpyHtoD_v2"),
                read: function(library, "cuMemcpyDtoH_v2"),
                launch: function(library, "cuLaunchKernel"),
                wait: function(library, "cuCtxSynchronize"),
            };
            good(
                (gpu.write)(gpu.weights, copy.as_ptr().cast(), copy.len()),
                "weights",
            );
            gpu
        }
    }
}

impl Launcher for Gpu {
    fn launch(
        &mut self,
        launch: Launch,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        let Launch { at, rows, cols } = launch;
        assert!(rows <= MOST_ROWS && output.len() <= rows);
        assert!(cols <= MOST_COLS && input.len() == cols);
        // As on the board: rows is a multiple of the 128 threads of a block.
        let blocks = (rows / 128) as c_uint;
        let mut weights = self.weights + at as u64;
        let (mut rows, mut cols) = (rows as u32, cols as u32);
        let mut arguments: [*mut c_void; 5] = [
            (&raw mut weights).cast(),
            (&raw mut self.input).cast(),
            (&raw mut self.output).cast(),
            (&raw mut rows).cast(),
            (&raw mut cols).cast(),
        ];
        let old = vec![f32::NAN; output.len()];
        // SAFETY: as above. The buffers on the GPU are large enough: just
        // checked, and the weights by the layout that filled them.
        unsafe {
            let bytes = size_of_val(output);
            good(
                (self.write)(self.input, input.as_ptr().cast(), size_of_val(input)),
                "input",
            );
            good(
                (self.write)(self.output, old.as_ptr().cast(), bytes),
                "old results",
            );
            let started = (self.launch)(
                self.kernel,
                blocks,
                1,
                1,
                128,
                1,
                1,
                0,
                null_mut(),
                arguments.as_mut_ptr(),
                null_mut(),
            );
            good(started, "cuLaunchKernel");
            good((self.wait)(), "cuCtxSynchronize");
            good(
                (self.read)(output.as_mut_ptr().cast(), self.output, bytes),
                "results",
            );
        }
        Ok(())
    }
}
