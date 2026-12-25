//! Build script: make chrome-UI changes reliably trigger a rebuild, and
//! stamp the binary with a hash of the UI it was built with.
//!
//! `include_str!` files are normally tracked by cargo, but the stamp
//! also lets the running binary report exactly which UI it serves (see
//! `ipc::ui_source_report`). Two silent traps made this necessary:
//! a pulled-but-not-rebuilt binary serves the OLD embedded UI, and a
//! stale `ui/` directory next to the executable shadows the embedded
//! copy even after a rebuild. Both look like "nothing changed" on the
//! laptop; the stamp makes them visible in the startup log instead.

use std::io::Write;

/// FNV-1a, 64-bit. `ipc.rs` has the same function for the runtime side
/// of the comparison — keep the two in sync.
fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn main() {
    let files = ["ui/index.html", "ui/styles.css", "ui/app.js"];
    for f in files {
        println!("cargo:rerun-if-changed={f}");
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    for f in files {
        if let Ok(bytes) = std::fs::read(f) {
            hash = fnv1a(&bytes, hash);
        }
    }
    if let Ok(out_dir) = std::env::var("OUT_DIR")
        && let Ok(mut file) = std::fs::File::create(format!("{out_dir}/ui_stamp.txt"))
    {
        let _ = write!(file, "{hash:016x}");
    }
}
