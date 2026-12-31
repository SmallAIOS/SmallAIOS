// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A second, independent description of what ACR reads, for tests only.
//!
//! Three flat tables: at this offset, this many bytes, this field, this value
//! or this part of a file. Every offset is written out, none is computed, and
//! nothing here is shared with the driver's builder. Written from NVIDIA's
//! structures and functions (nvgpu, `common/acr`, `common/gr/gr_falcon.c`).
//!
//! The price of written offsets: the tables hold for one set of file sizes.
//! [`build`] refuses any other.

extern crate std;

use std::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

/// The files that end up in the image or beside it. ACR's own three files are
/// not among them: they go into the GSP's memories, not into these pieces.
#[derive(Clone, Copy)]
pub struct Files<'a> {
    /// `gpmu_ucode_next_prod_image.bin`
    pub pmu_image: &'a [u8],
    /// `gpmu_ucode_next_prod_desc.bin`
    pub pmu_descriptor: &'a [u8],
    /// `pmu_pkc_prod_sig.bin`
    pub pmu_signature: &'a [u8],
    /// `gpccs_encrypt_prod.bin`
    pub gpccs_loader: &'a [u8],
    /// `gpccs_pkc_sig_encrypt.bin`
    pub gpccs_signature: &'a [u8],
    /// `fecs_encrypt_prod.bin`
    pub fecs_loader: &'a [u8],
    /// `fecs_pkc_sig_encrypt.bin`
    pub fecs_signature: &'a [u8],
    /// `NETC_img_prod_encrypted.bin`
    pub netlist: &'a [u8],
}

/// Physical byte addresses.
#[derive(Clone, Copy)]
pub struct Addresses {
    /// First byte of WPR1, from the hardware.
    pub wpr1: u64,
    /// The piece with the image.
    pub image: u64,
    /// The piece with the copy of the PMU's descriptor.
    pub pmu_descriptor: u64,
    /// The piece with ACR's descriptor.
    pub descriptor: u64,
}

/// What the pieces must hold, byte for byte.
pub struct Reference {
    /// Compare with [`IMAGE`].
    pub image: Vec<u8>,
    /// Compare with [`DESCRIPTOR`].
    pub descriptor: Vec<u8>,
    /// Compare with [`PMU_DESCRIPTOR`].
    pub pmu_descriptor: Vec<u8>,
    /// Mailbox 0 and 1: the address of ACR's descriptor, low half first.
    pub mailboxes: [u32; 2],
}

/// A file, or one of the four programs in the netlist.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    PmuImage,
    PmuDescriptor,
    PmuSignature,
    GpccsLoader,
    GpccsSignature,
    GpccsCode,
    GpccsData,
    FecsLoader,
    FecsSignature,
    FecsCode,
    FecsData,
}

/// Where the bytes of a field come from. All numbers are little-endian.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Zero,
    Word(u32),
    /// The part's bytes from this offset on.
    File(Part, usize),
    /// Low and high half of WPR1's start plus this.
    Wpr1Low(u64),
    Wpr1High(u64),
    /// 64 bits.
    ImageAddress,
    PmuDescriptorAddress,
}

use Part::*;
use Source::*;

/// Offset, length, name, source.
pub type Row = (usize, usize, &'static str, Source);

/// The image, without a hole from 0 to its end.
#[rustfmt::skip]
pub const IMAGE: &[Row] = &[
    // struct lsf_wpr_header, four times: the last program found comes first.
    (0x00000,       4, "WPR header PMU: program id", Word(13)),
    (0x00004,       4, "WPR header PMU: LSB header offset", Word(0x100)),
    (0x00008,       4, "WPR header PMU: owner", Word(1)),
    (0x0000c,       4, "WPR header PMU: lazy", Word(0)),
    (0x00010,       4, "WPR header PMU: version", File(PmuSignature, 2176)),
    (0x00014,       4, "WPR header PMU: status", Word(1)),
    (0x00018,       4, "WPR header GPCCS: program id", Word(3)),
    (0x0001c,       4, "WPR header GPCCS: LSB header offset", Word(0x2f100)),
    (0x00020,       4, "WPR header GPCCS: owner", Word(1)),
    (0x00024,       4, "WPR header GPCCS: lazy", Word(1)),
    (0x00028,       4, "WPR header GPCCS: version", File(GpccsSignature, 2176)),
    (0x0002c,       4, "WPR header GPCCS: status", Word(1)),
    (0x00030,       4, "WPR header FECS: program id", Word(2)),
    (0x00034,       4, "WPR header FECS: LSB header offset", Word(0x36100)),
    (0x00038,       4, "WPR header FECS: owner", Word(1)),
    (0x0003c,       4, "WPR header FECS: lazy", Word(1)),
    (0x00040,       4, "WPR header FECS: version", File(FecsSignature, 2176)),
    (0x00044,       4, "WPR header FECS: status", Word(1)),
    (0x00048,       4, "WPR end marker: program id", Word(0xffff_ffff)),
    (0x0004c,       4, "WPR end marker: LSB header offset", Zero),
    (0x00050,       4, "WPR end marker: owner", Zero),
    (0x00054,       4, "WPR end marker: lazy", Zero),
    (0x00058,       4, "WPR end marker: version", Zero),
    (0x0005c,       4, "WPR end marker: status", Zero),
    (0x00060,    0xa0, "gap after the WPR headers", Zero),
    // struct lsf_ucode_desc_wrapper: the file, but the id is set by the driver.
    (0x00100,       2, "signature PMU: kind", File(PmuSignature, 0)),
    (0x00102,       2, "signature PMU: layout version", File(PmuSignature, 2)),
    (0x00104,       4, "signature PMU: size", File(PmuSignature, 4)),
    (0x00108,       4, "signature PMU: program id", Word(13)),
    (0x0010c,       4, "signature PMU: which signatures are present", File(PmuSignature, 12)),
    (0x00110,       4, "signature PMU: signature size", File(PmuSignature, 16)),
    (0x00114,     512, "signature PMU: production signature, code", File(PmuSignature, 20)),
    (0x00314,     512, "signature PMU: production signature, data", File(PmuSignature, 532)),
    (0x00514,     512, "signature PMU: debug signature, code", File(PmuSignature, 1044)),
    (0x00714,     512, "signature PMU: debug signature, data", File(PmuSignature, 1556)),
    (0x00914,       8, "signature PMU: algorithms", File(PmuSignature, 2068)),
    (0x0091c,       4, "signature PMU: padding type", File(PmuSignature, 2076)),
    (0x00920,      88, "signature PMU: dependency map", File(PmuSignature, 2080)),
    (0x00978,       4, "signature PMU: dependency count", File(PmuSignature, 2168)),
    (0x0097c,       4, "signature PMU: versioning", File(PmuSignature, 2172)),
    (0x00980,       4, "signature PMU: version", File(PmuSignature, 2176)),
    (0x00984,       4, "signature PMU: program number", File(PmuSignature, 2180)),
    (0x00988,       4, "signature PMU: encrypted", File(PmuSignature, 2184)),
    (0x0098c,       8, "signature PMU: encryption algorithm", File(PmuSignature, 2188)),
    (0x00994,      16, "signature PMU: encryption start value", File(PmuSignature, 2196)),
    (0x009a4,      36, "signature PMU: reserved", File(PmuSignature, 2212)),
    // The rest of struct lsf_lsb_header_v1. NVIDIA first clears the slot's two
    // fields for the PMU, then sets them for every program.
    (0x009c8,       4, "LSB header PMU: program offset", Word(0x1000)),
    (0x009cc,       4, "LSB header PMU: code size", Word(0x8000)),
    (0x009d0,       4, "LSB header PMU: data size", Word(0x1e000)),
    (0x009d4,       4, "LSB header PMU: loader size", Word(0)),
    (0x009d8,       4, "LSB header PMU: loader place", Word(0)),
    (0x009dc,       4, "LSB header PMU: loader slot offset", Word(0x27000)),
    (0x009e0,       4, "LSB header PMU: loader slot size", Word(0x100)),
    (0x009e4,       4, "LSB header PMU: application code offset", Word(0)),
    (0x009e8,       4, "LSB header PMU: application code size", Word(0)),
    (0x009ec,       4, "LSB header PMU: application data offset", Word(0)),
    (0x009f0,       4, "LSB header PMU: application data size", Word(0)),
    (0x009f4,       4, "LSB header PMU: flags", Word(0)),
    (0x009f8,   0x608, "gap after the PMU's LSB header", Zero),
    (0x01000, 0x26000, "PMU program", File(PmuImage, 0)),
    (0x27000,   0x100, "PMU loader slot", Zero),
    (0x27100,  0x8000, "PMU reserve", Zero),
    // struct lsf_ucode_desc_wrapper: the file, but the id is set by the driver.
    (0x2f100,       2, "signature GPCCS: kind", File(GpccsSignature, 0)),
    (0x2f102,       2, "signature GPCCS: layout version", File(GpccsSignature, 2)),
    (0x2f104,       4, "signature GPCCS: size", File(GpccsSignature, 4)),
    (0x2f108,       4, "signature GPCCS: program id", Word(3)),
    (0x2f10c,       4, "signature GPCCS: which signatures are present", File(GpccsSignature, 12)),
    (0x2f110,       4, "signature GPCCS: signature size", File(GpccsSignature, 16)),
    (0x2f114,     512, "signature GPCCS: production signature, code", File(GpccsSignature, 20)),
    (0x2f314,     512, "signature GPCCS: production signature, data", File(GpccsSignature, 532)),
    (0x2f514,     512, "signature GPCCS: debug signature, code", File(GpccsSignature, 1044)),
    (0x2f714,     512, "signature GPCCS: debug signature, data", File(GpccsSignature, 1556)),
    (0x2f914,       8, "signature GPCCS: algorithms", File(GpccsSignature, 2068)),
    (0x2f91c,       4, "signature GPCCS: padding type", File(GpccsSignature, 2076)),
    (0x2f920,      88, "signature GPCCS: dependency map", File(GpccsSignature, 2080)),
    (0x2f978,       4, "signature GPCCS: dependency count", File(GpccsSignature, 2168)),
    (0x2f97c,       4, "signature GPCCS: versioning", File(GpccsSignature, 2172)),
    (0x2f980,       4, "signature GPCCS: version", File(GpccsSignature, 2176)),
    (0x2f984,       4, "signature GPCCS: program number", File(GpccsSignature, 2180)),
    (0x2f988,       4, "signature GPCCS: encrypted", File(GpccsSignature, 2184)),
    (0x2f98c,       8, "signature GPCCS: encryption algorithm", File(GpccsSignature, 2188)),
    (0x2f994,      16, "signature GPCCS: encryption start value", File(GpccsSignature, 2196)),
    (0x2f9a4,      36, "signature GPCCS: reserved", File(GpccsSignature, 2212)),
    (0x2f9c8,       4, "LSB header GPCCS: program offset", Word(0x30000)),
    (0x2f9cc,       4, "LSB header GPCCS: code size", Word(0x5000)),
    (0x2f9d0,       4, "LSB header GPCCS: data size", Word(0x1000)),
    (0x2f9d4,       4, "LSB header GPCCS: loader size", Word(0x100)),
    (0x2f9d8,       4, "LSB header GPCCS: loader place", File(GpccsLoader, 8)),
    (0x2f9dc,       4, "LSB header GPCCS: loader slot offset", Word(0x36000)),
    (0x2f9e0,       4, "LSB header GPCCS: loader slot size", Word(0x100)),
    (0x2f9e4,       4, "LSB header GPCCS: application code offset", Word(0x100)),
    (0x2f9e8,       4, "LSB header GPCCS: application code size", Word(0x4f00)),
    (0x2f9ec,       4, "LSB header GPCCS: application data offset", Word(0x5000)),
    (0x2f9f0,       4, "LSB header GPCCS: application data size", Word(0x1000)),
    // Loaded through registers.
    (0x2f9f4,       4, "LSB header GPCCS: flags", Word(8)),
    (0x2f9f8,   0x608, "gap after the GPCCS's LSB header", Zero),
    (0x30000,   0x100, "GPCCS program: loader", File(GpccsLoader, 16)),
    (0x30100,  0x4f00, "GPCCS program: code", File(GpccsCode, 0)),
    (0x35000,  0x1000, "GPCCS program: data", File(GpccsData, 0)),
    // struct flcn_bl_dmem_desc.
    (0x36000,      16, "GPCCS loader descriptor: reserved", Zero),
    (0x36010,      16, "GPCCS loader descriptor: signature", Zero),
    (0x36020,       4, "GPCCS loader descriptor: DMA index", Word(0)),
    (0x36024,       4, "GPCCS loader descriptor: code address, low", Wpr1Low(0x30100)),
    (0x36028,       4, "GPCCS loader descriptor: code address, high", Wpr1High(0x30100)),
    (0x3602c,       4, "GPCCS loader descriptor: code offset", Word(0)),
    (0x36030,       4, "GPCCS loader descriptor: code size", Word(0x4f00)),
    (0x36034,       4, "GPCCS loader descriptor: secure code offset", Word(0)),
    (0x36038,       4, "GPCCS loader descriptor: secure code size", Word(0)),
    (0x3603c,       4, "GPCCS loader descriptor: entry", Word(0)),
    (0x36040,       4, "GPCCS loader descriptor: data address, low", Wpr1Low(0x35000)),
    (0x36044,       4, "GPCCS loader descriptor: data address, high", Wpr1High(0x35000)),
    (0x36048,       4, "GPCCS loader descriptor: data size", Word(0x1000)),
    (0x3604c,       4, "GPCCS loader descriptor: argc", Word(1)),
    (0x36050,       4, "GPCCS loader descriptor: argv", Word(0)),
    (0x36054,    0xac, "rest of the GPCCS loader slot", Zero),
    // struct lsf_ucode_desc_wrapper: the file, but the id is set by the driver.
    (0x36100,       2, "signature FECS: kind", File(FecsSignature, 0)),
    (0x36102,       2, "signature FECS: layout version", File(FecsSignature, 2)),
    (0x36104,       4, "signature FECS: size", File(FecsSignature, 4)),
    (0x36108,       4, "signature FECS: program id", Word(2)),
    (0x3610c,       4, "signature FECS: which signatures are present", File(FecsSignature, 12)),
    (0x36110,       4, "signature FECS: signature size", File(FecsSignature, 16)),
    (0x36114,     512, "signature FECS: production signature, code", File(FecsSignature, 20)),
    (0x36314,     512, "signature FECS: production signature, data", File(FecsSignature, 532)),
    (0x36514,     512, "signature FECS: debug signature, code", File(FecsSignature, 1044)),
    (0x36714,     512, "signature FECS: debug signature, data", File(FecsSignature, 1556)),
    (0x36914,       8, "signature FECS: algorithms", File(FecsSignature, 2068)),
    (0x3691c,       4, "signature FECS: padding type", File(FecsSignature, 2076)),
    (0x36920,      88, "signature FECS: dependency map", File(FecsSignature, 2080)),
    (0x36978,       4, "signature FECS: dependency count", File(FecsSignature, 2168)),
    (0x3697c,       4, "signature FECS: versioning", File(FecsSignature, 2172)),
    (0x36980,       4, "signature FECS: version", File(FecsSignature, 2176)),
    (0x36984,       4, "signature FECS: program number", File(FecsSignature, 2180)),
    (0x36988,       4, "signature FECS: encrypted", File(FecsSignature, 2184)),
    (0x3698c,       8, "signature FECS: encryption algorithm", File(FecsSignature, 2188)),
    (0x36994,      16, "signature FECS: encryption start value", File(FecsSignature, 2196)),
    (0x369a4,      36, "signature FECS: reserved", File(FecsSignature, 2212)),
    (0x369c8,       4, "LSB header FECS: program offset", Word(0x37000)),
    (0x369cc,       4, "LSB header FECS: code size", Word(0x8a00)),
    (0x369d0,       4, "LSB header FECS: data size", Word(0x1600)),
    (0x369d4,       4, "LSB header FECS: loader size", Word(0x100)),
    (0x369d8,       4, "LSB header FECS: loader place", File(FecsLoader, 8)),
    (0x369dc,       4, "LSB header FECS: loader slot offset", Word(0x41000)),
    (0x369e0,       4, "LSB header FECS: loader slot size", Word(0x100)),
    (0x369e4,       4, "LSB header FECS: application code offset", Word(0x100)),
    (0x369e8,       4, "LSB header FECS: application code size", Word(0x8900)),
    (0x369ec,       4, "LSB header FECS: application data offset", Word(0x8a00)),
    (0x369f0,       4, "LSB header FECS: application data size", Word(0x1600)),
    (0x369f4,       4, "LSB header FECS: flags", Word(0)),
    (0x369f8,   0x608, "gap after the FECS's LSB header", Zero),
    (0x37000,   0x100, "FECS program: loader", File(FecsLoader, 16)),
    (0x37100,  0x8900, "FECS program: code", File(FecsCode, 0)),
    (0x3fa00,  0x1600, "FECS program: data", File(FecsData, 0)),
    (0x41000,      16, "FECS loader descriptor: reserved", Zero),
    (0x41010,      16, "FECS loader descriptor: signature", Zero),
    (0x41020,       4, "FECS loader descriptor: DMA index", Word(0)),
    (0x41024,       4, "FECS loader descriptor: code address, low", Wpr1Low(0x37100)),
    (0x41028,       4, "FECS loader descriptor: code address, high", Wpr1High(0x37100)),
    (0x4102c,       4, "FECS loader descriptor: code offset", Word(0)),
    (0x41030,       4, "FECS loader descriptor: code size", Word(0x8900)),
    (0x41034,       4, "FECS loader descriptor: secure code offset", Word(0)),
    (0x41038,       4, "FECS loader descriptor: secure code size", Word(0)),
    (0x4103c,       4, "FECS loader descriptor: entry", Word(0)),
    (0x41040,       4, "FECS loader descriptor: data address, low", Wpr1Low(0x3fa00)),
    (0x41044,       4, "FECS loader descriptor: data address, high", Wpr1High(0x3fa00)),
    (0x41048,       4, "FECS loader descriptor: data size", Word(0x1600)),
    (0x4104c,       4, "FECS loader descriptor: argc", Word(1)),
    (0x41050,       4, "FECS loader descriptor: argv", Word(0)),
    (0x41054,    0xac, "rest of the FECS loader slot", Zero),
];

/// struct flcn2_acr_desc: ACR takes WPR1's bounds from the hardware, so both
/// regions stay empty.
#[rustfmt::skip]
pub const DESCRIPTOR: &[Row] = &[
    (0,  4, "ACR descriptor: WPR region id", Word(0)),
    (4,  4, "ACR descriptor: WPR offset", Word(0)),
    (8,  4, "ACR descriptor: number of regions", Word(1)),
    (12, 4, "ACR descriptor: region 0, start", Word(0)),
    (16, 4, "ACR descriptor: region 0, end", Word(0)),
    (20, 4, "ACR descriptor: region 0, id", Word(0)),
    (24, 4, "ACR descriptor: region 0, read mask", Word(0)),
    (28, 4, "ACR descriptor: region 0, write mask", Word(0)),
    (32, 4, "ACR descriptor: region 0, client mask", Word(0)),
    (36, 4, "ACR descriptor: region 0, shadow address", Word(0)),
    (40, 4, "ACR descriptor: region 1, start", Word(0)),
    (44, 4, "ACR descriptor: region 1, end", Word(0)),
    (48, 4, "ACR descriptor: region 1, id", Word(0)),
    (52, 4, "ACR descriptor: region 1, read mask", Word(0)),
    (56, 4, "ACR descriptor: region 1, write mask", Word(0)),
    (60, 4, "ACR descriptor: region 1, client mask", Word(0)),
    (64, 4, "ACR descriptor: region 1, shadow address", Word(0)),
    (68, 4, "ACR descriptor: image size", Word(0x41100)),
    (72, 8, "ACR descriptor: image address", ImageAddress),
    (80, 8, "ACR descriptor: PMU descriptor address", PmuDescriptorAddress),
    (88, 4, "ACR descriptor: mode", Word(0)),
    (92, 4, "ACR descriptor: padding", Zero),
];

/// struct falcon_next_core_ucode_desc: the first 60 bytes of the file.
#[rustfmt::skip]
pub const PMU_DESCRIPTOR: &[Row] = &[
    (0,  4, "PMU descriptor: version", File(PmuDescriptor, 0)),
    (4,  4, "PMU descriptor: loader offset", File(PmuDescriptor, 4)),
    (8,  4, "PMU descriptor: loader size", File(PmuDescriptor, 8)),
    (12, 4, "PMU descriptor: parameter offset", File(PmuDescriptor, 12)),
    (16, 4, "PMU descriptor: parameter size", File(PmuDescriptor, 16)),
    (20, 4, "PMU descriptor: ELF offset", File(PmuDescriptor, 20)),
    (24, 4, "PMU descriptor: ELF size", File(PmuDescriptor, 24)),
    (28, 4, "PMU descriptor: application version", File(PmuDescriptor, 28)),
    (32, 4, "PMU descriptor: manifest offset", File(PmuDescriptor, 32)),
    (36, 4, "PMU descriptor: manifest size", File(PmuDescriptor, 36)),
    (40, 4, "PMU descriptor: monitor data offset", File(PmuDescriptor, 40)),
    (44, 4, "PMU descriptor: monitor data size", File(PmuDescriptor, 44)),
    (48, 4, "PMU descriptor: monitor code offset", File(PmuDescriptor, 48)),
    (52, 4, "PMU descriptor: monitor code size", File(PmuDescriptor, 52)),
    (56, 4, "PMU descriptor: monitor flag and padding", File(PmuDescriptor, 56)),
];

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*four))
}

/// The one region of the netlist with this id.
fn region(netlist: &[u8], id: u32) -> Option<&[u8]> {
    let mut found = (0..word(netlist, 4)? as usize)
        .filter(|entry| word(netlist, 8 + 12 * entry) == Some(id))
        .map(|entry| {
            let size = word(netlist, 12 + 12 * entry)? as usize;
            let start = word(netlist, 16 + 12 * entry)? as usize;
            netlist.get(start..)?.get(..size)
        });
    let only = found.next()?;
    found.next().is_none().then_some(only)?
}

impl<'a> Files<'a> {
    fn part(&self, part: Part) -> &'a [u8] {
        let region = |id| region(self.netlist, id).unwrap_or(&[]);
        match part {
            PmuImage => self.pmu_image,
            PmuDescriptor => self.pmu_descriptor,
            PmuSignature => self.pmu_signature,
            GpccsLoader => self.gpccs_loader,
            GpccsSignature => self.gpccs_signature,
            FecsLoader => self.fecs_loader,
            FecsSignature => self.fecs_signature,
            FecsData => region(0),
            FecsCode => region(1),
            GpccsData => region(2),
            GpccsCode => region(3),
        }
    }

    /// Whether the tables' offsets hold for these files.
    fn check(&self) -> Result<(), String> {
        let sizes = [
            (PmuImage, 0x26000),
            (PmuDescriptor, 76),
            (PmuSignature, 2248),
            (GpccsLoader, 272),
            (GpccsSignature, 2248),
            (GpccsCode, 0x4f00),
            (GpccsData, 0x1000),
            (FecsLoader, 272),
            (FecsSignature, 2248),
            (FecsCode, 0x8900),
            (FecsData, 0x1600),
        ];
        for (part, size) in sizes {
            let found = self.part(part).len();
            if found != size {
                return Err(format!("{part:?}: {found} bytes, the tables need {size}"));
            }
        }
        for part in [GpccsLoader, FecsLoader] {
            if word(self.part(part), 4) != Some(0x100) {
                return Err(format!("{part:?}: the tables need a loader of 256 bytes"));
            }
        }
        // Loader offset, loader size and parameter size are the code size;
        // the ELF is the data and ends in the image's last page.
        let field = |at| word(self.pmu_descriptor, at).map_or(u64::MAX >> 8, u64::from);
        if field(4) + field(8) + field(16) != 0x8000 {
            return Err("PmuDescriptor: the tables need 0x8000 bytes before the ELF".to_string());
        }
        if !(0x1d001..=0x1e000).contains(&field(24)) {
            return Err("PmuDescriptor: the tables need an ELF of 0x1e pages".to_string());
        }
        Ok(())
    }
}

fn fill(rows: &[Row], files: &Files, addresses: &Addresses) -> Vec<u8> {
    let mut out = Vec::new();
    for &(offset, length, name, source) in rows {
        let bytes = match source {
            Zero => vec![0; length],
            Word(value) => value.to_le_bytes().to_vec(),
            File(part, at) => files.part(part)[at..][..length].to_vec(),
            Wpr1Low(more) => (addresses.wpr1 + more).to_le_bytes()[..4].to_vec(),
            Wpr1High(more) => (addresses.wpr1 + more).to_le_bytes()[4..].to_vec(),
            ImageAddress => addresses.image.to_le_bytes().to_vec(),
            PmuDescriptorAddress => addresses.pmu_descriptor.to_le_bytes().to_vec(),
        };
        assert_eq!((offset, length), (out.len(), bytes.len()), "table: {name}");
        out.extend(bytes);
    }
    out
}

/// What the three pieces must hold. An error means that the files are not of
/// the sizes the tables were written for, not that they are bad.
pub fn build(files: &Files, addresses: &Addresses) -> Result<Reference, String> {
    files.check()?;
    let descriptor = addresses.descriptor;
    Ok(Reference {
        image: fill(IMAGE, files, addresses),
        descriptor: fill(DESCRIPTOR, files, addresses),
        pmu_descriptor: fill(PMU_DESCRIPTOR, files, addresses),
        mailboxes: [descriptor as u32, (descriptor >> 32) as u32],
    })
}

/// The first field in which `found` differs. `found` may be the whole piece:
/// what follows the last field must then be zero. Bytes that come from a file
/// are never in the message.
pub fn first_difference(rows: &[Row], wanted: &[u8], found: &[u8]) -> Option<String> {
    for &(offset, length, name, source) in rows {
        let wanted = &wanted[offset..][..length];
        let Some(found) = found.get(offset..).and_then(|rest| rest.get(..length)) else {
            return Some(format!("{name}: cut off, only {} bytes", found.len()));
        };
        if let Some(at) = (0..length).find(|&at| wanted[at] != found[at]) {
            let place = format!("{name}: byte {at} of {length}, at {:#x}", offset + at);
            return Some(match source {
                File(part, from) => format!("{place}, is not {part:?} byte {}", from + at),
                Zero => format!("{place}, is not zero"),
                _ => format!("{place}, wanted {wanted:02x?}, found {found:02x?}"),
            });
        }
    }
    let rest = found.get(wanted.len()..)?;
    let at = wanted.len() + rest.iter().position(|&byte| byte != 0)?;
    Some(format!("after the last field: at {at:#x}, is not zero"))
}

mod tests {
    use super::*;

    const TABLES: [&[Row]; 3] = [IMAGE, DESCRIPTOR, PMU_DESCRIPTOR];

    const ADDRESSES: Addresses = Addresses {
        wpr1: 0x4_7d00_0000,
        image: 0x2_7be0_3000,
        pmu_descriptor: 0x2_7be4_5000,
        descriptor: 0x2_7be4_6000,
    };

    /// Invented contents, no two files alike. Made for this file's checks:
    /// headers the reference does not read are noise.
    struct StandIns([Vec<u8>; 8]);

    fn noise(seed: u32, length: usize) -> Vec<u8> {
        let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            // Never zero, so that a missing copy always shows.
            state as u8 | 1
        };
        (0..length).map(|_| next()).collect()
    }

    fn put(bytes: &mut [u8], at: usize, words: &[u32]) {
        for (i, word) in words.iter().enumerate() {
            bytes[at + 4 * i..][..4].copy_from_slice(&word.to_le_bytes());
        }
    }

    impl StandIns {
        fn new() -> Self {
            let mut descriptor = noise(2, 76);
            put(
                &mut descriptor,
                4,
                &[0, 0x6000, 0x6000, 0x2000, 0x8000, 0x1d123],
            );
            let loader = |seed| {
                let mut loader = noise(seed, 272);
                put(&mut loader, 4, &[0x100]);
                loader
            };
            // The regions in another order than their ids.
            let mut netlist = noise(8, 0x10100);
            put(&mut netlist, 4, &[4]);
            put(&mut netlist, 8, &[3, 0x4f00, 0x100, 0, 0x1600, 0x5000]);
            put(&mut netlist, 32, &[1, 0x8900, 0x6600, 2, 0x1000, 0xef00]);
            Self([
                noise(1, 0x26000),
                descriptor,
                noise(3, 2248),
                loader(4),
                noise(5, 2248),
                loader(6),
                noise(7, 2248),
                netlist,
            ])
        }

        fn files(&self) -> Files<'_> {
            let [a, b, c, d, e, f, g, h] = &self.0;
            Files {
                pmu_image: a,
                pmu_descriptor: b,
                pmu_signature: c,
                gpccs_loader: d,
                gpccs_signature: e,
                fecs_loader: f,
                fecs_signature: g,
                netlist: h,
            }
        }
    }

    #[test]
    fn the_tables_have_no_hole_and_no_name_twice() {
        for (rows, size) in TABLES.into_iter().zip([0x41100, 96, 60]) {
            let mut end = 0;
            for (i, &(offset, length, name, _)) in rows.iter().enumerate() {
                assert_eq!(offset, end, "{name}");
                assert!(rows[..i].iter().all(|row| row.2 != name), "{name}");
                end += length;
            }
            assert_eq!(end, size);
        }
    }

    #[test]
    fn every_changed_field_is_named() {
        let files = StandIns::new();
        for wpr1 in [0x4_7d00_0000, 0x2_7d00_0000, 0x7d00_0000] {
            let addresses = Addresses { wpr1, ..ADDRESSES };
            let made = build(&files.files(), &addresses).unwrap();
            assert_eq!(made.mailboxes, [0x7be4_6000, 2]);
            let pieces = [made.image, made.descriptor, made.pmu_descriptor];
            for (rows, wanted) in TABLES.into_iter().zip(pieces) {
                let mut found = wanted.clone();
                found.resize(wanted.len().next_multiple_of(4096), 0);
                assert_eq!(first_difference(rows, &wanted, &found), None);
                for &(offset, length, name, _) in rows {
                    for at in [offset, offset + length - 1] {
                        found[at] ^= 0x10;
                        let message = first_difference(rows, &wanted, &found).unwrap();
                        assert!(message.starts_with(&format!("{name}: ")), "{message}");
                        found[at] ^= 0x10;
                    }
                }
                *found.last_mut().unwrap() = 1;
                let message = first_difference(rows, &wanted, &found).unwrap();
                assert!(message.starts_with("after the last field"), "{message}");
                let short = &wanted[..wanted.len() - 1];
                let message = first_difference(rows, &wanted, short).unwrap();
                assert!(message.contains("cut off"), "{message}");
            }
        }
    }

    #[test]
    fn files_of_other_sizes_are_refused() {
        let good = StandIns::new();
        assert!(build(&good.files(), &ADDRESSES).is_ok());
        let refused = |change: &dyn Fn(&mut [Vec<u8>; 8])| {
            let mut files = StandIns::new();
            change(&mut files.0);
            assert!(build(&files.files(), &ADDRESSES).is_err());
        };
        for file in 0..7 {
            refused(&|files| files[file].truncate(59));
            refused(&|files| files[file].push(0));
        }
        refused(&|files| files[7].truncate(20));
        // A region twice, none of an id, a region past the end.
        refused(&|files| put(&mut files[7], 20, &[3]));
        refused(&|files| put(&mut files[7], 20, &[9]));
        refused(&|files| put(&mut files[7], 40, &[0xffff_ff00]));
        for loader in [3, 5] {
            refused(&|files| put(&mut files[loader], 4, &[0xfc]));
        }
        refused(&|files| put(&mut files[1], 16, &[0x1000]));
        for elf in [0x1d000, 0x1e001] {
            refused(&|files| put(&mut files[1], 24, &[elf]));
        }
    }

    /// The owner's own files, from the directory in `ORIN_GPU_FIRMWARE`.
    /// Prints sizes and counts only.
    #[test]
    #[ignore = "needs the owner's firmware files"]
    fn the_owners_files_fit_the_tables() {
        let directory = std::path::PathBuf::from(std::env::var("ORIN_GPU_FIRMWARE").unwrap());
        let read = |name: &str| std::fs::read(directory.join(name)).unwrap();
        let files = StandIns([
            read("gpmu_ucode_next_prod_image.bin"),
            read("gpmu_ucode_next_prod_desc.bin"),
            read("pmu_pkc_prod_sig.bin"),
            read("gpccs_encrypt_prod.bin"),
            read("gpccs_pkc_sig_encrypt.bin"),
            read("fecs_encrypt_prod.bin"),
            read("fecs_pkc_sig_encrypt.bin"),
            read("NETC_img_prod_encrypted.bin"),
        ]);
        let made = build(&files.files(), &ADDRESSES).unwrap();
        for (what, rows, bytes) in [
            ("image", IMAGE, &made.image),
            ("ACR descriptor", DESCRIPTOR, &made.descriptor),
            ("PMU descriptor", PMU_DESCRIPTOR, &made.pmu_descriptor),
        ] {
            std::println!("{what}: {} bytes, {} fields", bytes.len(), rows.len());
        }
        // The id is set by the driver. It must be the one that was signed.
        for (signature, id) in [(2, 13), (4, 3), (6, 2)] {
            assert_eq!(word(&files.0[signature], 8), Some(id));
        }
    }
}
