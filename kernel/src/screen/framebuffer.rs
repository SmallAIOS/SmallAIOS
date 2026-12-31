// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Whether display memory may be written directly, once UEFI is gone.
//!
//! The device tree says where it is, UEFI's graphics service said what it
//! looks like, the MMU says how it is mapped and UEFI's memory map says what
//! else is there. None of them is trusted alone: any doubt is a [`Refusal`].

use super::{Format, Surface, SurfaceError};
use crate::fdt::{Fdt, Node};

pub const PAGE: u64 = 4096;
/// Longer lines than this are taken for a wrong value.
const MAX_LINE_BYTES: u32 = 64 * 1024;
/// End of the addresses the page tables can describe.
const END: u64 = 1 << 48;

/// A `simple-framebuffer` node of the device tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Description<'a> {
    pub base: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub line_bytes: u32,
    pub format: &'a str,
}

/// What UEFI's graphics service said about the same screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    pub width: u32,
    pub height: u32,
    pub pixels_per_line: u32,
    /// `EFI_GRAPHICS_PIXEL_FORMAT`.
    pub format: u32,
    /// 0 if it does not say.
    pub base: u64,
}

/// Why nothing is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The device tree has no such node that is enabled.
    NoNode,
    SeveralNodes,
    /// The node lacks this, or it makes no sense.
    Property(&'static str),
    /// The device tree and the graphics service differ in this.
    Disagree(&'static str),
    Surface(SurfaceError),
    /// Not at a page's start, or beyond the end of all addresses.
    Address,
    /// Nobody says what lives there.
    NoMemoryMap,
    /// Something else lives there: type in UEFI's memory map, and where.
    InUse(u32, u64),
    NotWritable(u64),
    MappedElsewhere(u64),
    /// Ordinary cached memory: a picture there would show only in part.
    Cached(u64),
}

impl Refusal {
    pub fn name(&self) -> &'static str {
        match self {
            Self::NoNode => "no enabled framebuffer in the device tree",
            Self::SeveralNodes => "more than one framebuffer in the device tree",
            Self::Property(_) => "the framebuffer node has a bad ",
            Self::Disagree(_) => "device tree and graphics service disagree about the ",
            Self::Surface(SurfaceError::Empty) => "the screen has no size",
            Self::Surface(SurfaceError::UnknownFormat) => "unknown pixel format",
            Self::Surface(SurfaceError::LineLength) => "impossible line length",
            Self::Surface(SurfaceError::TooSmall) => "the lines do not fit into its size",
            Self::Address => "impossible address",
            Self::NoMemoryMap => "there is no memory map",
            Self::InUse(..) => "the memory is used for something else",
            Self::NotWritable(_) => "a page is not mapped for writing",
            Self::MappedElsewhere(_) => "a page is mapped to another address",
            Self::Cached(_) => "a page is mapped as cached memory",
        }
    }

    /// What the name is about, if it names a thing.
    pub fn detail(&self) -> &'static str {
        match self {
            Self::Property(what) | Self::Disagree(what) => what,
            _ => "",
        }
    }

    /// The address it is about.
    pub fn address(&self) -> Option<u64> {
        match *self {
            Self::InUse(_, at)
            | Self::NotWritable(at)
            | Self::MappedElsewhere(at)
            | Self::Cached(at) => Some(at),
            _ => None,
        }
    }
}

impl<'a> Description<'a> {
    /// The one enabled `simple-framebuffer` node.
    pub fn find(fdt: &Fdt<'a>) -> Result<Self, Refusal> {
        let mut found: Option<Node<'a>> = None;
        let mut count = 0;
        fdt.find(|node| {
            if node.is_compatible("simple-framebuffer") && node.is_enabled() {
                count += 1;
                found = Some(*node);
            }
            false
        });
        if count > 1 {
            return Err(Refusal::SeveralNodes);
        }
        let node = found.ok_or(Refusal::NoNode)?;

        let number = |name| node.cell(name, 0).ok_or(Refusal::Property(name));
        // Its own address, or that of the reserved memory it points to. On
        // the Orin only the second is there.
        let (base, size) = if node.property("reg").is_some() {
            node.address(0)
        } else {
            node.cell("memory-region", 0)
                .and_then(|phandle| fdt.by_phandle(phandle))
                .filter(|region| region.is_enabled())
                .and_then(|region| region.address(0))
        }
        .ok_or(Refusal::Property("address"))?;
        let format = node
            .property("format")
            .and_then(|bytes| core::str::from_utf8(bytes.strip_suffix(b"\0")?).ok())
            .ok_or(Refusal::Property("format"))?;
        Ok(Self {
            base,
            size,
            width: number("width")?,
            height: number("height")?,
            line_bytes: number("stride")?,
            format,
        })
    }

    /// Whether this makes sense and agrees with `service`. Says nothing yet
    /// about the memory itself.
    pub fn check(&self, service: &Service) -> Result<Surface, Refusal> {
        if self.width != service.width {
            return Err(Refusal::Disagree("width"));
        }
        if self.height != service.height {
            return Err(Refusal::Disagree("height"));
        }
        if Some(self.line_bytes) != service.pixels_per_line.checked_mul(4) {
            return Err(Refusal::Disagree("line length"));
        }
        if service.base != 0 && service.base != self.base {
            return Err(Refusal::Disagree("address"));
        }
        let surface = Surface::new(
            self.width,
            self.height,
            self.line_bytes,
            self.format,
            self.size,
        )
        .map_err(Refusal::Surface)?;
        if self.line_bytes > MAX_LINE_BYTES {
            return Err(Refusal::Surface(SurfaceError::LineLength));
        }
        let agrees = match service.format {
            0 => surface.format() == Format::Xbgr,
            1 => surface.format() == Format::Xrgb,
            // "Block copy only": the service does not say.
            3 => true,
            _ => false,
        };
        if !agrees {
            return Err(Refusal::Disagree("pixel format"));
        }
        let end = self.base.checked_add(self.size).ok_or(Refusal::Address)?;
        if self.base == 0 || !self.base.is_multiple_of(PAGE) || end > END {
            return Err(Refusal::Address);
        }
        Ok(surface)
    }
}

/// Whether anything but the display may live in `size` bytes from `base`.
/// `map` is UEFI's memory map: type, first address and number of pages.
/// Everything the kernel uses came from UEFI and is listed there: its image,
/// its stack, the page tables and the heap. Display memory is reserved, a
/// device, or not listed.
pub fn check_unused(
    base: u64,
    size: u64,
    map: impl Iterator<Item = (u32, u64, u64)>,
) -> Result<(), Refusal> {
    const RESERVED: u32 = 0;
    const DEVICE: u32 = 11;
    let mut entries = 0;
    for (kind, start, pages) in map {
        entries += 1;
        let end = start.saturating_add(pages.saturating_mul(PAGE));
        let apart = end <= base || base.saturating_add(size) <= start;
        if !apart && !matches!(kind, RESERVED | DEVICE) {
            return Err(Refusal::InUse(kind, start));
        }
    }
    if entries == 0 {
        return Err(Refusal::NoMemoryMap);
    }
    Ok(())
}

/// Whether every page of `size` bytes from `base` may be written. `translate`
/// is what the MMU makes of a write to an address, as in `PAR_EL1`.
pub fn check_pages(base: u64, size: u64, translate: impl Fn(u64) -> u64) -> Result<(), Refusal> {
    const ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;
    for page in (base..base.saturating_add(size)).step_by(PAGE as usize) {
        let par = translate(page);
        if par & 1 != 0 {
            return Err(Refusal::NotWritable(page));
        }
        if par & ADDRESS != page {
            return Err(Refusal::MappedElsewhere(page));
        }
        // Device memory of any kind, or Normal non-cacheable.
        if !matches!(par >> 56, 0x00 | 0x04 | 0x08 | 0x0C | 0x44) {
            return Err(Refusal::Cached(page));
        }
    }
    Ok(())
}
