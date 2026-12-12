use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=COOLVIEW_BUILD_SHA");
    println!("cargo:rerun-if-env-changed=COOLVIEW_BUILD_CHANNEL");

    let build_sha = resolve_build_sha();
    let build_channel = resolve_build_channel();

    println!("cargo:rustc-env=COOLVIEW_BUILD_SHA={build_sha}");
    println!("cargo:rustc-env=COOLVIEW_BUILD_CHANNEL={build_channel}");
}

fn resolve_build_sha() -> String {
    if let Ok(raw) = std::env::var("COOLVIEW_BUILD_SHA") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    if let Ok(output) = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        && output.status.success()
        && let Ok(stdout) = String::from_utf8(output.stdout)
    {
        let trimmed = stdout.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    "dev".to_string()
}

fn resolve_build_channel() -> &'static str {
    match std::env::var("COOLVIEW_BUILD_CHANNEL") {
        Ok(raw) => {
            let normalized = raw.trim();
            if normalized.eq_ignore_ascii_case("release")
                || normalized.eq_ignore_ascii_case("stable")
            {
                "stable"
            } else {
                "preview"
            }
        }
        Err(_) => "preview",
    }
}
