// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! NIST ACVP vectors for SHA3-256, SHA3-512, SHAKE128 and SHAKE256.
//!
//! Cases whose message is not a whole number of bytes are left out, because
//! the interface takes bytes. Their number is asserted.

use super::super::sha3::{sha3_256, sha3_512, Sha3_256, Sha3_512, Shake};
use super::{debug, same, Case, Corpus};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const DATA: &str = include_str!("../../../testdata/crypto/sha3.txt");

/// A fixed-length hash with its one-shot and its incremental form.
trait Hash {
    fn one_shot(data: &[u8]) -> Vec<u8>;
    fn in_pieces<'a>(pieces: impl Iterator<Item = &'a [u8]>) -> Vec<u8>;
}

struct H256;
impl Hash for H256 {
    fn one_shot(data: &[u8]) -> Vec<u8> {
        sha3_256(data).as_bytes().to_vec()
    }
    fn in_pieces<'a>(pieces: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
        let mut hasher = Sha3_256::new();
        pieces.for_each(|piece| hasher.update(piece).unwrap());
        hasher.finalize().unwrap().as_bytes().to_vec()
    }
}

struct H512;
impl Hash for H512 {
    fn one_shot(data: &[u8]) -> Vec<u8> {
        sha3_512(data).to_vec()
    }
    fn in_pieces<'a>(pieces: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
        let mut hasher = Sha3_512::new();
        pieces.for_each(|piece| hasher.update(piece));
        hasher.finalize().to_vec()
    }
}

/// Single messages, hashed at once and in pieces of 7 bytes.
fn hash_aft<H: Hash>(case: &Case) -> Result<(), String> {
    let (msg, md) = (case.bytes("msg"), case.bytes("md"));
    same("digest", &H::one_shot(&msg), &md)?;
    same("digest in pieces", &H::in_pieces(msg.chunks(7)), &md)
}

/// ACVP Monte Carlo test: 100 results after 1000 chained hashes each.
fn hash_mct<H: Hash>(case: &Case) -> Result<(), String> {
    let mut md = case.bytes("msg");
    let expected: Vec<&str> = case.text("md").split(',').collect();
    assert_eq!(expected.len(), 100);
    for want in expected {
        for _ in 0..1000 {
            md = H::one_shot(&md);
        }
        same("chained digest", &md, &super::unhex(want))?;
    }
    Ok(())
}

/// ACVP large data test: a short text repeated up to 1 to 8 GiB.
fn hash_ldt<H: Hash>(case: &Case) -> Result<(), String> {
    let content = case.bytes("content");
    let total = case.number("bytes");
    let block = content.repeat((1 << 20) / content.len());
    assert!(total.is_multiple_of(block.len()));
    let pieces = core::iter::repeat_n(block.as_slice(), total / block.len());
    same("digest", &H::in_pieces(pieces), &case.bytes("md"))
}

/// Run a SHAKE with input pieces of 7 and output pieces of 5 bytes.
fn xof<const RATE: usize>(msg: &[u8], len: usize, whole: bool) -> Vec<u8> {
    let mut shake = Shake::<RATE>::new();
    let mut out = vec![0; len];
    if whole {
        shake.absorb(msg).unwrap();
        shake.squeeze(&mut out).unwrap();
    } else {
        msg.chunks(7).for_each(|part| shake.absorb(part).unwrap());
        out.chunks_mut(5)
            .for_each(|part| shake.squeeze(part).unwrap());
    }
    out
}

/// Single messages. The output may end inside a byte: revision `1.0` of the
/// vectors keeps its bits at the low end, revision `FIPS202` at the high end.
fn xof_aft<const RATE: usize>(case: &Case, high_end: bool) -> Result<(), String> {
    let (msg, md) = (case.bytes("msg"), case.bytes("md"));
    let bits = case.number("outbits");
    for whole in [true, false] {
        let mut out = xof::<RATE>(&msg, bits.div_ceil(8), whole);
        if !bits.is_multiple_of(8) {
            let last = out.last_mut().unwrap();
            *last &= (1 << (bits % 8)) - 1;
            if high_end {
                *last <<= 8 - bits % 8;
            }
        }
        same(if whole { "output" } else { "output in pieces" }, &out, &md)?;
    }
    Ok(())
}

/// ACVP Monte Carlo test for XOFs: the output decides the next output length.
fn xof_mct<const RATE: usize>(case: &Case) -> Result<(), String> {
    let (min, max) = (case.number("min").div_ceil(8), case.number("max") / 8);
    let mut len = max;
    let mut md = case.bytes("msg");
    let expected: Vec<&str> = case.text("md").split(',').collect();
    assert_eq!(expected.len(), 100);
    for want in expected {
        for _ in 0..1000 {
            md.resize(16, 0);
            md = xof::<RATE>(&md, len, true);
            let tail: [u8; 2] = md[md.len() - 2..].try_into().map_err(debug)?;
            len = min + usize::from(u16::from_be_bytes(tail)) % (max - min + 1);
        }
        same("chained output", &md, &super::unhex(want))?;
    }
    Ok(())
}

#[test]
#[cfg_attr(miri, ignore = "400,000 chained hashes take days under Miri")]
fn acvp_sha3_and_shake() {
    let mut c = Corpus::parse(DATA);
    c.run("sha3-256-aft", 151, 1043, hash_aft::<H256>);
    c.run("sha3-256-mct", 1, 0, hash_mct::<H256>);
    c.run("sha3-512-aft", 86, 596, hash_aft::<H512>);
    c.run("sha3-512-mct", 1, 0, hash_mct::<H512>);
    c.run("shake128-aft", 174, 1218, |t| xof_aft::<168>(t, false));
    c.run("shake128-mct", 1, 0, xof_mct::<168>);
    c.run("shake128-vot", 512, 0, |t| xof_aft::<168>(t, false));
    c.run("shake128-fips202-aft", 269, 0, |t| xof_aft::<168>(t, true));
    c.run("shake256-aft", 143, 1005, |t| xof_aft::<136>(t, false));
    c.run("shake256-mct", 1, 0, xof_mct::<136>);
    c.run("shake256-vot", 512, 0, |t| xof_aft::<136>(t, false));
    c.run("shake256-fips202-aft", 237, 0, |t| xof_aft::<136>(t, true));
    // These eight run in the test below.
    assert_eq!(c.groups.remove("sha3-256-ldt").unwrap().len(), 4);
    assert_eq!(c.groups.remove("sha3-512-ldt").unwrap().len(), 4);
    c.finish();
}

/// 30 GiB of input. `just crypto-large-vectors` runs it, and CI does too.
#[test]
#[ignore = "30 GiB of input: needs an optimised build (`just crypto-large-vectors`)"]
fn acvp_sha3_large_data() {
    let mut c = Corpus::parse(DATA);
    c.run("sha3-256-ldt", 4, 0, hash_ldt::<H256>);
    c.run("sha3-512-ldt", 4, 0, hash_ldt::<H512>);
}
