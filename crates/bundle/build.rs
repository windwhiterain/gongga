//! Embeds the programs when the `payload` feature asks for them.
//!
//! See `docs/notes/bundle-main.md`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The payload is other packages' code; without this it stays stale until
    // this file is touched.
    if let Ok(root) = std::env::var("CARGO_MANIFEST_DIR") {
        let root = Path::new(&root).join("../..");
        println!("cargo:rerun-if-changed={}", root.join("crates").display());
        println!(
            "cargo:rerun-if-changed={}",
            root.join("Cargo.toml").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            root.join("Cargo.lock").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            root.join("cover.png").display()
        );
        // The payload comes from a script outside this package: it and the
        // Windows wrappers it uses are inputs too.
        for at in [
            "scripts/build.sh",
            "scripts/cross_payload.sh",
            "scripts/zig_cc.cmd",
            "scripts/zig_cc.ps1",
            "scripts/zig_ar.cmd",
            "scripts/zig_ar.ps1",
        ] {
            println!("cargo:rerun-if-changed={}", root.join(at).display());
        }
    }
    // A commit touches nothing under `crates/`, but it changes what the embedded
    // programs report.
    if let Some(ref_file) = git_ref() {
        println!("cargo:rerun-if-changed={}", ref_file.display());
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo always sets OUT_DIR"));
    // This script writes here, so it makes the directory: a copy into a missing
    // one fails the build.
    std::fs::create_dir_all(&out).expect("creating OUT_DIR");
    let mut generated = String::new();
    if std::env::var_os("CARGO_FEATURE_PAYLOAD").is_some() {
        generated.push_str("pub const EMBEDDED: &[(&str, &[u8])] = &[\n");
        for (name, path) in payload() {
            // From OUT_DIR: `include_bytes!` makes the file an input, and the
            // nested build rewrites its own output on every run.
            let copy = out.join(format!(
                "embedded-{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            std::fs::copy(&path, &copy).unwrap_or_else(|e| {
                panic!("copying {} to {}: {e}", path.display(), copy.display())
            });
            generated.push_str(&format!(
                "    ({name:?}, include_bytes!({:?})),\n",
                copy.display().to_string()
            ));
        }
        generated.push_str("];\n");
    } else {
        generated.push_str("pub const EMBEDDED: &[(&str, &[u8])] = &[];\n");
    }
    std::fs::write(out.join("embedded.rs"), generated).expect("writing the embedded table");
}

/// The ref a commit moves: `.git/HEAD` reads `ref: refs/heads/x` and never changes.
fn git_ref() -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    let target = head.trim().strip_prefix("ref:")?.trim().to_string();
    Some(dir.join(target))
}

/// The programs this build carries, built by `scripts/build.sh`.
///
/// # Invariant
///
/// One script builds both halves: this platform's five programs, and the runner and
/// relay for the other desktop, so a bundle installed on either can serve a peer.
/// What it reports is the manifest, name to file; an empty answer is a failed
/// build, never an empty distribution.
///
/// # Invariant
///
/// The nested build gets a target directory of its own: the parent holds a lock on
/// the one it is using, and a child that waited for it would deadlock the build
/// that started it. The profile is the parent's, so an embedded program is the
/// same kind of build as the head that carries it.
fn payload() -> Vec<(String, PathBuf)> {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let root = manifest_dir.join("../..");
    // `PROFILE` is a directory name; `--profile` wants the profile name, and
    // cargo reserves `debug` for the `dev` profile.
    let profile = match std::env::var("PROFILE").as_deref() {
        Ok("release") => "release",
        _ => "dev",
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo always sets OUT_DIR"));
    let manifest = out.join("payload.tsv");
    let target = root.join("target/bundle-payload");
    let mut cmd = Command::new(shell());
    cmd.arg(path_arg(&root.join("scripts/build.sh")))
        .args(["--profile", profile])
        .arg("--out")
        .arg(path_arg(&out.join("payload")))
        .arg("--manifest")
        .arg(path_arg(&manifest))
        .arg("--target-dir")
        .arg(path_arg(&target))
        .arg("--cargo")
        .arg(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string()))
        .current_dir(&root)
        // The payload is built for this compile: inheriting the feature would
        // make the nested build a bundle too.
        .env_remove("CARGO_FEATURE_PAYLOAD")
        // Without `remote`, build only this platform's programs. The peer's pair needs a cross compiler and a fetch.
        .env_remove("CARGO_FEATURE_REMOTE")
        // The nested build is a payload build, never another bundle.
        .env_remove("CARGO_FEATURE_DESKTOP");
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
        cmd.arg("--desktop");
    }
    if std::env::var_os("CARGO_FEATURE_REMOTE").is_none() {
        cmd.arg("--local-only");
    }
    let output = cmd.output().expect("running scripts/build.sh");
    assert!(
        output.status.success(),
        "building the payload failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let said = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|e| panic!("reading {}: {e}", manifest.display()));
    let mut programs = Vec::new();
    for line in said.lines() {
        let Some((name, path)) = line.split_once('\t') else {
            panic!("the payload manifest has no tab on this line: {line:?}");
        };
        programs.push((name.to_string(), PathBuf::from(path)));
    }
    assert!(
        !programs.is_empty(),
        "the payload manifest at {} names no programs",
        manifest.display()
    );
    programs
}

/// The shell `scripts/build.sh` is written for.
fn shell() -> PathBuf {
    std::env::var_os("GONGGA_BASH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("bash"))
}

/// A path cargo and bash both read: forward slashes, which Windows accepts too.
fn path_arg(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
