//! Small helpers shared by Wallpaper Studio and its screen saver.

use std::io::Write;
use std::path::Path;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

/// Replaces a file in one step, so an interrupted save leaves the old one.
pub fn write(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, file)
}

/// A number below `n` from Windows' own generator, every one equally likely.
pub fn random(n: u32) -> u32 {
    let fair = u32::MAX - u32::MAX % n.max(1);
    loop {
        let mut bytes = [0; 4];
        let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        assert!(status.is_ok(), "Windows gave no random numbers");
        let v = u32::from_le_bytes(bytes);
        if v < fair {
            return v % n.max(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_number_comes_up_about_equally() {
        let mut counts = [0u32; 156];
        for _ in 0..156 * 200 {
            counts[random(156) as usize] += 1;
        }
        // 200 expected; 100 off is seven standard deviations.
        assert!(counts.iter().all(|c| (100..300).contains(c)), "{counts:?}");
        assert_eq!(random(1), 0);
    }

    #[test]
    fn a_file_is_replaced_whole() {
        let dir = std::env::temp_dir().join(format!("tc-files-{}", random(1 << 30)));
        let file = dir.join("a").join("b.json");
        write(&file, b"one").unwrap();
        write(&file, b"two").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert!(!file.with_extension("tmp").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
