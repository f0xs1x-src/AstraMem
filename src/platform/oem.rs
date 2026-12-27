use crate::util::logger::log;
use std::process::Command;

pub fn output(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .output()
        .map_or_else(|_| String::new(), |o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

pub fn getprop(key: &str) -> String {
    output("getprop", &[key])
}

fn rom() -> &'static str {
    let has = |key: &str| !getprop(key).is_empty();
    if has("ro.mi.os.version.name") {
        "HyperOS"
    } else if has("ro.miui.ui.version.name") {
        "MIUI"
    } else if has("ro.build.version.oneui") {
        "OneUI"
    } else if has("ro.build.version.oplusrom") || has("ro.build.version.opporom") {
        "ColorOS/realmeUI/OxygenOS"
    } else if has("ro.vivo.os.version") {
        "Funtouch/OriginOS"
    } else {
        "AOSP/lainnya"
    }
}

fn package(component: &str) -> Option<String> {
    let (pkg, _) = component.lines().last()?.trim().split_once('/')?;
    pkg.contains('.').then(|| pkg.to_string())
}

pub fn auto_protect() -> Vec<String> {
    let keyboard = package(&output("settings", &["get", "secure", "default_input_method"]));
    let launcher = package(&output(
        "cmd",
        &[
            "package",
            "resolve-activity",
            "--brief",
            "-a",
            "android.intent.action.MAIN",
            "-c",
            "android.intent.category.HOME",
        ],
    ));
    let found: Vec<String> = keyboard.into_iter().chain(launcher).collect();
    log(&format!("rom={} auto_protect={}", rom(), found.join(",")));
    found
}
