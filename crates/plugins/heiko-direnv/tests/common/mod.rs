//! What the tests of heiko-direnv share.

use std::path::Path;

use heiko_agent::launch::Launch;

/// What `script` prints, run in `dir` the way `launch` says.
pub fn run(launch: &Launch, dir: &Path, script: &str) -> String {
    let (program, args) = launch.argv("/bin/sh".as_ref(), ["-c", script]);
    let out = std::process::Command::new(program)
        .args(args)
        .envs(launch.env.iter().map(|(k, v)| (k, v)))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}
