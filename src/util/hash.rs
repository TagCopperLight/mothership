use anyhow::Result;
use md5::Md5;
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

pub fn md5(bytes: &[u8]) -> String {
    hex(&Md5::digest(bytes))
}

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn sha256_file(path: &Path) -> Result<Option<String>> {
    let Some(mut file) = crate::util::file::if_found(fs::File::open(path))? else {
        return Ok(None);
    };
    let mut digest = Sha256::new();
    let mut chunk = [0u8; 1 << 16];
    loop {
        match file.read(&mut chunk)? {
            0 => return Ok(Some(hex(&digest.finalize()))),
            read => digest.update(&chunk[..read]),
        }
    }
}

pub fn md5_file(path: &Path) -> Result<Option<String>> {
    let Some(mut file) = crate::util::file::if_found(fs::File::open(path))? else {
        return Ok(None);
    };
    let mut digest = Md5::new();
    let mut chunk = [0u8; 1 << 16];
    loop {
        match file.read(&mut chunk)? {
            0 => return Ok(Some(hex(&digest.finalize()))),
            read => digest.update(&chunk[..read]),
        }
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub struct Fields(Sha256);

impl Fields {
    pub fn new() -> Self {
        Fields(Sha256::new())
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }

    pub fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}
