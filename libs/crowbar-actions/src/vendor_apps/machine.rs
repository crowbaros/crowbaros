//! Which libc this machine runs, for a vendor that ships a program for
//! glibc and another for musl. Base is glibc, but a recipe is not only for
//! Base. The system's libc is the one its own programs load: the program
//! interpreter `/bin/sh` names, read from its ELF header.

use std::io::Read;
use std::path::Path;

/// Whether the system's programs run on musl's libc.
pub fn is_musl() -> bool {
    interpreter(Path::new("/bin/sh"))
        .map(|loader| loader.contains("musl"))
        // A shell linked statically names no loader: this program's own
        // libc is the best guess then.
        .unwrap_or(cfg!(target_env = "musl"))
}

/// The program interpreter, `PT_INTERP`, that a 64-bit little-endian ELF
/// file names, as x86_64 and aarch64 programs are. None for anything else.
fn interpreter(program: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(program)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    interpreter_of(&bytes)
}

fn interpreter_of(elf: &[u8]) -> Option<String> {
    const PT_INTERP: u32 = 3;
    // The magic, then ELFCLASS64 and ELFDATA2LSB.
    if elf.get(..6)? != b"\x7fELF\x02\x01" {
        return None;
    }
    let u16_at = |at: usize| Some(u16::from_le_bytes(elf.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(elf.get(at..at + 4)?.try_into().ok()?));
    let u64_at = |at: usize| Some(u64::from_le_bytes(elf.get(at..at + 8)?.try_into().ok()?));
    let headers = usize::try_from(u64_at(0x20)?).ok()?;
    let size = usize::from(u16_at(0x36)?);
    let count = usize::from(u16_at(0x38)?);
    (0..count).find_map(|i| {
        let header = headers.checked_add(i.checked_mul(size)?)?;
        if u32_at(header)? != PT_INTERP {
            return None;
        }
        let offset = usize::try_from(u64_at(header + 0x08)?).ok()?;
        let length = usize::try_from(u64_at(header + 0x20)?).ok()?;
        let name = elf.get(offset..offset.checked_add(length)?)?;
        let name = name.strip_suffix(b"\0").unwrap_or(name);
        String::from_utf8(name.to_vec()).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start of a 64-bit ELF program whose one program header names
    /// this interpreter.
    fn elf_naming(loader: &str) -> Vec<u8> {
        let mut elf = vec![0u8; 0x40 + 0x38];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[0x20..0x28].copy_from_slice(&0x40u64.to_le_bytes());
        elf[0x36..0x38].copy_from_slice(&0x38u16.to_le_bytes());
        elf[0x38..0x3a].copy_from_slice(&1u16.to_le_bytes());
        elf[0x40..0x44].copy_from_slice(&3u32.to_le_bytes());
        let offset = elf.len() as u64;
        elf[0x48..0x50].copy_from_slice(&offset.to_le_bytes());
        elf[0x60..0x68].copy_from_slice(&(loader.len() as u64 + 1).to_le_bytes());
        elf.extend_from_slice(loader.as_bytes());
        elf.push(0);
        elf
    }

    #[test]
    fn the_loader_a_program_names_is_read_from_its_header() {
        assert_eq!(
            interpreter_of(&elf_naming("/lib/ld-musl-x86_64.so.1")).as_deref(),
            Some("/lib/ld-musl-x86_64.so.1")
        );
        assert_eq!(
            interpreter_of(&elf_naming("/lib64/ld-linux-x86-64.so.2")).as_deref(),
            Some("/lib64/ld-linux-x86-64.so.2")
        );
        assert_eq!(interpreter_of(b"#!/bin/sh\n"), None);
        let mut cut = elf_naming("/lib/ld-musl-x86_64.so.1");
        cut.truncate(0x50);
        assert_eq!(interpreter_of(&cut), None);
    }

    #[test]
    fn this_machine_s_shell_names_the_libc_this_test_was_built_for() {
        // Where this test runs, its own libc is the system's, as in Base's
        // build root and on the host.
        if let Some(loader) = interpreter(Path::new("/bin/sh")) {
            assert_eq!(loader.contains("musl"), cfg!(target_env = "musl"), "{loader}");
        }
        assert_eq!(is_musl(), cfg!(target_env = "musl"));
    }
}
