//! `butterfly` command-line tool.
//!
//!   butterfly check <app-dir>                validate butterfly.toml
//!   butterfly preview <app-dir>              lay out the demo screen and print it as text
//!   butterfly build <app-dir>                compile an app to build/<name>/<name>
//!   butterfly run <app-dir> [--build-only]   build the app, then launch it
//!   butterfly ipa inspect <file.ipa>         inspect an IPA without executing it
//!   butterfly ipa load <file.ipa>            statically map an arm64 image; never execute it
//!
//! Building needs `swiftc` on PATH, plus SDL2 and SDL2_ttf visible to pkg-config.

mod ipa;

use butterfly_core::{Backend, Rect, TextBackend, ViewKind, ViewTree};
use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};
use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

const USAGE: &str =
    "usage: butterfly <check|preview|build|run> <app-dir> [--build-only]\n       butterfly ipa inspect <file.ipa> [--imports]\n       butterfly ipa load <file.ipa>\n       butterfly doctor";

#[derive(Debug, Deserialize)]
struct Manifest {
    app: AppSection,
}

#[derive(Debug, Deserialize)]
struct AppSection {
    name: String,
    bundle_id: String,
    entry: String,
    #[serde(default = "default_version")]
    version: String,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

fn load_manifest(dir: &Path) -> Result<Manifest, Box<dyn Error>> {
    let path = dir.join("butterfly.toml");
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let manifest: Manifest = toml::from_str(&text)?;
    validate(&manifest, dir)?;
    Ok(manifest)
}

fn validate(m: &Manifest, dir: &Path) -> Result<(), Box<dyn Error>> {
    if m.app.name.trim().is_empty() {
        return Err("app.name must not be empty".into());
    }
    let valid_bundle = m.app.bundle_id.split('.').count() >= 2
        && m.app
            .bundle_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !valid_bundle {
        return Err(format!("invalid bundle_id: {}", m.app.bundle_id).into());
    }
    let entry: PathBuf = dir.join(&m.app.entry);
    if !entry.is_file() {
        return Err(format!("entry file not found: {}", entry.display()).into());
    }
    Ok(())
}

/// The demo screen used until the Swift side can drive the tree itself.
fn demo_tree() -> Result<ViewTree, Box<dyn Error>> {
    let mut tree = ViewTree::new();
    let root = tree.create(ViewKind::Container);
    let label = tree.create(ViewKind::Label {
        text: "Hello, Butterfly".into(),
    });
    let button = tree.create(ViewKind::Button {
        title: "Tap me".into(),
    });
    tree.add_subview(root, label)?;
    tree.add_subview(root, button)?;
    tree.set_root(root)?;
    tree.layout(Rect {
        x: 0.0,
        y: 0.0,
        width: 390.0,
        height: 844.0,
    })?;
    Ok(tree)
}

/// The Butterfly repository root. Found at compile time from this crate's location,
/// so `butterfly build` must be run from a build of this repository.
fn repo_root() -> Result<PathBuf, Box<dyn Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    root.canonicalize()
        .map_err(|e| format!("cannot find the Butterfly repository: {e}").into())
}

/// Collects every `.swift` file under `dir` (recursively), sorted for stable builds.
fn swift_sources(dir: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
        for entry in fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else if path.extension() == Some(OsStr::new("swift")) {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Directories that hold a Swift toolchain or the libraries it needs on this machine.
/// Checked in order: BUTTERFLY_SWIFT_BIN, the PATH, then common install locations.
/// Returns (extra PATH entries, extra LD_LIBRARY_PATH entries).
fn toolchain_dirs() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut bin_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("BUTTERFLY_SWIFT_BIN") {
        bin_dirs.push(PathBuf::from(dir));
    }
    for candidate in [
        format!("{home}/.local/share/swift/usr/bin"),
        "/opt/swift/usr/bin".to_string(),
        "/usr/share/swift/usr/bin".to_string(),
    ] {
        let dir = PathBuf::from(candidate);
        if dir.join("swiftc").is_file() {
            bin_dirs.push(dir);
        }
    }

    let mut lib_dirs: Vec<PathBuf> = Vec::new();
    for candidate in [format!("{home}/.local/lib"), "/usr/local/lib".to_string()] {
        let dir = PathBuf::from(candidate);
        if dir.join("libncurses.so.6").exists() {
            lib_dirs.push(dir);
        }
    }
    (bin_dirs, lib_dirs)
}

/// The PATH and LD_LIBRARY_PATH values to give child tools (swiftc, the built app).
fn toolchain_env() -> Vec<(&'static str, String)> {
    let (bin_dirs, lib_dirs) = toolchain_dirs();
    let join = |dirs: &[PathBuf], rest: Option<String>| {
        let mut parts: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        if let Some(rest) = rest.filter(|r| !r.is_empty()) {
            parts.push(rest);
        }
        parts.join(":")
    };
    vec![
        ("PATH", join(&bin_dirs, std::env::var("PATH").ok())),
        (
            "LD_LIBRARY_PATH",
            join(&lib_dirs, std::env::var("LD_LIBRARY_PATH").ok()),
        ),
    ]
}

/// Runs a tool and fails if it exits with an error.
fn run_tool(program: &str, args: &[String], cwd: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    for (key, value) in toolchain_env() {
        cmd.env(key, value);
    }
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let status = cmd.status().map_err(|e| {
        format!(
            "cannot run {program}: {e}. Install Swift 6.3 or set BUTTERFLY_SWIFT_BIN to the directory that contains swiftc"
        )
    })?;
    if !status.success() {
        return Err(format!("{program} failed ({status})").into());
    }
    Ok(())
}

/// Prints each prerequisite with OK or MISSING and the fix for anything missing.
/// Returns true only if every check passed.
fn doctor() -> bool {
    let mut all_ok = true;
    let mut report = |name: &str, ok: bool, fix: &str| {
        if ok {
            println!("ok       {name}");
        } else {
            println!("MISSING  {name}: {fix}");
            all_ok = false;
        }
    };

    let (_, lib_dirs) = toolchain_dirs();
    let env = toolchain_env();
    let swiftc_version = Command::new("swiftc")
        .arg("--version")
        .envs(env.iter().map(|(k, v)| (*k, v.clone())))
        .output();
    let swift_ok = matches!(&swiftc_version, Ok(out) if out.status.success());
    let swift_detail = match &swiftc_version {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    };
    report(
        format!("swiftc {swift_detail}").trim_end(),
        swift_ok,
        "install Swift 6.3 or set BUTTERFLY_SWIFT_BIN to the folder that contains swiftc",
    );
    let ncurses_ok =
        !lib_dirs.is_empty() || Path::new("/usr/lib/x86_64-linux-gnu/libncurses.so.6").exists();
    report(
        "libncurses (needed by swiftc)",
        ncurses_ok,
        "sudo apt install libncurses6",
    );

    for (package, fix) in [
        ("sdl2", "sudo apt install libsdl2-dev"),
        ("SDL2_ttf", "sudo apt install libsdl2-ttf-dev"),
        ("webkit2gtk-4.1", "sudo apt install libwebkit2gtk-4.1-dev"),
    ] {
        let found = Command::new("pkg-config")
            .args(["--exists", package])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        report(package, found, fix);
    }

    let font = "/usr/share/fonts/TTF/DejaVuSans.ttf";
    report(
        font,
        Path::new(font).exists(),
        "sudo apt install fonts-dejavu-core",
    );

    all_ok
}

/// Link flags for SDL2 and SDL2_ttf, from pkg-config.
fn sdl_link_flags() -> Result<Vec<String>, Box<dyn Error>> {
    let out = Command::new("pkg-config")
        .args(["--libs", "sdl2", "SDL2_ttf", "webkit2gtk-4.1"])
        .output()
        .map_err(|e| format!("cannot run pkg-config: {e}"))?;
    if !out.status.success() {
        return Err("SDL2, SDL2_ttf, or WebKitGTK 4.1 not found by pkg-config".into());
    }
    Ok(String::from_utf8(out.stdout)?
        .split_whitespace()
        .filter(|flag| *flag != "-pthread")
        .map(String::from)
        .collect())
}

/// Compiles the runtime, ButterflyKit, and an app folder into `build/<name>/<name>`.
/// Returns the path of the executable.
fn build_app(app_dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let root = repo_root()?;
    let app_dir = app_dir
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", app_dir.display()))?;
    let name = app_dir
        .file_name()
        .ok_or("app folder has no name")?
        .to_string_lossy()
        .into_owned();

    let out = root.join("build").join(&name);
    let modules = out.join("modules");
    let header_dir = root.join("sdk/ButterflyKit/Sources/CButterfly/include");
    let kit_src = root.join("sdk/ButterflyKit/Sources/ButterflyKit");
    let runtime_lib = root.join("target/debug/libbutterfly_abi.a");
    let sdl = sdl_link_flags()?;

    println!("==> runtime (cargo build -p butterfly-abi)");
    run_tool(
        "cargo",
        &strings(&["build", "-q", "-p", "butterfly-abi"]),
        Some(&root),
    )?;

    // A clang module map, so `import CButterfly` resolves to the C header.
    fs::create_dir_all(&modules)?;
    let modulemap = modules.join("module.modulemap");
    fs::write(
        &modulemap,
        format!(
            "module CButterfly {{\n    header \"{}\"\n    export *\n}}\n",
            header_dir.join("butterfly.h").display()
        ),
    )?;
    let modulemap_arg = format!("-fmodule-map-file={}", modulemap.display());

    println!("==> ButterflyKit");
    let mut kit: Vec<String> = strings(&[
        "-parse-as-library",
        "-emit-module",
        "-emit-library",
        "-module-name",
        "ButterflyKit",
        "-I",
    ]);
    kit.push(modules.display().to_string());
    kit.extend(strings(&["-Xcc"]));
    kit.push(modulemap_arg.clone());
    kit.extend(strings(&["-emit-module-path"]));
    kit.push(
        modules
            .join("ButterflyKit.swiftmodule")
            .display()
            .to_string(),
    );
    kit.extend(
        swift_sources(&kit_src)?
            .iter()
            .map(|p| p.display().to_string()),
    );
    kit.extend(strings(&["-o"]));
    kit.push(out.join("libButterflyKit.so").display().to_string());
    kit.push(runtime_lib.display().to_string());
    kit.extend(sdl.clone());
    kit.extend(strings(&["-ldl", "-lpthread", "-lm"]));
    run_tool("swiftc", &kit, None)?;

    let mut module_libs: Vec<String> = Vec::new();
    for module in [
        "UIKit",
        "AppKit",
        "CoreMedia",
        "CoreMIDI",
        "CoreServices",
        "CoreVideo",
        "WebKit",
        "CoreFoundation",
        "CoreGraphics",
        "CoreText",
        "QuartzCore",
        "ImageIO",
        "AVFoundation",
        "AudioToolbox",
        "CoreMotion",
        "CoreLocation",
        "Metal",
        "OpenGLES",
    ] {
        println!("==> {module} compatibility module");
        let source_dir = root.join("sdk/ButterflyKit/Sources").join(module);
        let sources = swift_sources(&source_dir)?;
        if sources.is_empty() {
            continue;
        }
        let mut shim = strings(&[
            "-parse-as-library",
            "-emit-module",
            "-module-name",
            module,
            "-I",
        ]);
        shim.push(modules.display().to_string());
        shim.extend(strings(&["-emit-module-path"]));
        shim.push(
            modules
                .join(format!("{module}.swiftmodule"))
                .display()
                .to_string(),
        );
        shim.extend(sources.iter().map(|p| p.display().to_string()));
        // Build the module as a shared library too, so apps that use its code can link it.
        let lib = out.join(format!("lib{module}.so"));
        shim.extend(strings(&["-emit-library", "-o"]));
        shim.push(lib.display().to_string());
        shim.extend(strings(&["-L"]));
        shim.push(out.display().to_string());
        shim.extend(strings(&["-lButterflyKit", "-Xlinker", "-rpath", "-Xlinker"]));
        shim.push(out.display().to_string());
        run_tool("swiftc", &shim, None)?;
        module_libs.push(module.to_string());
    }

    println!("==> app: {name}");
    let sources = swift_sources(&app_dir.join("src"))?;
    if sources.is_empty() {
        return Err(format!("no .swift sources in {}/src", app_dir.display()).into());
    }
    let exe = out.join(&name);
    let mut app: Vec<String> = sources.iter().map(|p| p.display().to_string()).collect();
    // Optimize the app so per-frame drawing code (such as the raycaster) runs at full speed.
    app.extend(strings(&["-O"]));
    app.extend(strings(&["-I"]));
    app.push(modules.display().to_string());
    app.extend(strings(&["-Xcc"]));
    app.push(modulemap_arg);
    app.extend(strings(&["-L"]));
    app.push(out.display().to_string());
    app.extend(strings(&[
        "-lButterflyKit",
        "-Xlinker",
        "-rpath",
        "-Xlinker",
    ]));
    app.push(out.display().to_string());
    app.push(runtime_lib.display().to_string());
    app.extend(sdl);
    app.extend(module_libs.iter().map(|m| format!("-l{m}")));
    app.extend(strings(&["-ldl", "-lpthread", "-lm", "-o"]));
    app.push(exe.display().to_string());
    run_tool("swiftc", &app, None)?;

    println!("==> built {}", exe.display());
    Ok(exe)
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ipa") {
        let show_imports = args.iter().any(|a| a == "--imports");
        let show = args.iter().any(|a| a == "--show");
        // Each `--tap <title>` names a button to press, in order.
        let tap_titles: Vec<String> = args
            .windows(2)
            .filter(|pair| pair[0] == "--tap")
            .map(|pair| pair[1].clone())
            .collect();
        // `--type <text>` types into the first text field before the taps run.
        let type_text: Option<String> = args
            .windows(2)
            .find(|pair| pair[0] == "--type")
            .map(|pair| pair[1].clone());
        let positional: Vec<&String> = args
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(i, a)| {
                a.as_str() != "--imports"
                    && a.as_str() != "--show"
                    && a.as_str() != "--tap"
                    && a.as_str() != "--type"
                    && !(*i >= 1 && (args[*i - 1] == "--tap" || args[*i - 1] == "--type"))
            })
            .map(|(_, a)| a)
            .collect();
        match positional.as_slice() {
            [cmd, file] if cmd.as_str() == "inspect" => {
                return inspect_ipa(&PathBuf::from(file), show_imports);
            }
            [cmd, file] if cmd.as_str() == "load" => {
                return load_ipa(&PathBuf::from(file));
            }
            [cmd, file] if cmd.as_str() == "run" => {
                return run_ipa(&PathBuf::from(file), show, &tap_titles, type_text.as_deref());
            }
            _ => {
                eprintln!("usage: butterfly ipa inspect <file.ipa> [--imports] | load <file.ipa> | run <file.ipa>");
                process::exit(2);
            }
        }
    }
    if args.first().map(String::as_str) == Some("doctor") {
        process::exit(if doctor() { 0 } else { 1 });
    }
    let (Some(cmd), Some(dir)) = (args.first(), args.get(1)) else {
        eprintln!("{USAGE}");
        process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let build_only = args.iter().any(|a| a == "--build-only");

    let manifest = load_manifest(&dir)?;
    match cmd.as_str() {
        "check" => {
            println!(
                "ok: {} {} ({})",
                manifest.app.name, manifest.app.version, manifest.app.bundle_id
            );
        }
        "preview" => {
            let tree = demo_tree()?;
            let mut backend = TextBackend::default();
            backend.present(&tree)?;
            print!("{}", backend.output);
        }
        "build" => {
            build_app(&dir)?;
        }
        "run" => {
            let exe = build_app(&dir)?;
            if !build_only {
                let status = Command::new(&exe)
                    .status()
                    .map_err(|e| format!("cannot launch {}: {e}", exe.display()))?;
                if !status.success() {
                    return Err(format!("{} exited with {status}", exe.display()).into());
                }
            }
        }
        other => {
            eprintln!("unknown command: {other}\n{USAGE}");
            process::exit(2);
        }
    }
    Ok(())
}

fn inspect_ipa(path: &Path, show_imports: bool) -> Result<(), Box<dyn Error>> {
    let metadata = ipa::inspect_file(path)?;
    println!("Bundle ID: {}", metadata.bundle_identifier);
    if let Some(name) = &metadata.app_name {
        println!("App name: {name}");
    }
    if let Some(version) = &metadata.version {
        println!("Version: {version}");
    }
    if let Some(build) = &metadata.build_version {
        println!("Build: {build}");
    }
    println!("Executable: {}", metadata.executable_path);
    let implemented = if show_imports {
        implemented_names()?
    } else {
        HashSet::new()
    };
    match butterfly_macho::parse(&metadata.executable_bytes) {
        Ok(binary) => {
            for (index, slice) in binary.slices.iter().enumerate() {
                println!("Mach-O slice {}:", index + 1);
                println!("  architecture: {:?}", slice.architecture);
                println!("  file type: {:?}", slice.file_type);
                println!(
                    "  encrypted: {}",
                    if slice.is_encrypted() { "yes" } else { "no" }
                );
                println!("  dylibs: {}", slice.dylibs.join(", "));
                if show_imports {
                    print_imports(&slice.imports, &implemented);
                }
            }
        }
        Err(error) => println!("Mach-O metadata: unavailable ({error})"),
    }
    println!("Static inspection only; the app was not extracted or executed.");
    Ok(())
}

/// Class and type names declared as public in ButterflyKit's Swift sources.
fn implemented_names() -> Result<HashSet<String>, Box<dyn Error>> {
    let dir = repo_root()?.join("sdk/ButterflyKit/Sources/ButterflyKit");
    let mut names = HashSet::new();
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().and_then(OsStr::to_str) != Some("swift") {
            continue;
        }
        for line in fs::read_to_string(&path)?.lines() {
            let trimmed = line.trim_start();
            if !(trimmed.starts_with("public ") || trimmed.starts_with("open ")) {
                continue;
            }
            let words: Vec<&str> = trimmed.split_whitespace().collect();
            let Some(pos) = words
                .iter()
                .position(|w| matches!(*w, "class" | "struct" | "enum" | "protocol"))
            else {
                continue;
            };
            if let Some(word) = words.get(pos + 1) {
                let name: String = word
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    names.insert(name);
                }
            }
        }
    }
    Ok(names)
}

fn is_objc_runtime_symbol(name: &str) -> bool {
    const PREFIXES: [&str; 7] = [
        "_objc_",
        "_class_",
        "_object_",
        "_method_",
        "_sel_",
        "_protocol_",
        "_property_",
    ];
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Prints imports grouped by kind, marking the Objective-C classes ButterflyKit declares.
fn print_imports(imports: &[String], implemented: &HashSet<String>) {
    let mut classes = BTreeSet::new();
    let mut runtime = BTreeSet::new();
    let mut other = BTreeSet::new();
    for name in imports {
        if let Some(class) = name.strip_prefix("_OBJC_CLASS_$_") {
            classes.insert(class.to_string());
        } else if name.starts_with("_OBJC_METACLASS_$_") {
            // Metaclass references follow their class; listed with the class.
        } else if is_objc_runtime_symbol(name) {
            runtime.insert(name.clone());
        } else {
            other.insert(name.clone());
        }
    }

    let (have, lack): (Vec<&String>, Vec<&String>) = classes
        .iter()
        .partition(|c| implemented.contains(c.as_str()));
    println!("  imports: {} external symbols", imports.len());
    println!(
        "    Objective-C classes: {} ({} declared in ButterflyKit)",
        classes.len(),
        have.len()
    );
    if !have.is_empty() {
        println!("      declared: {}", join(&have));
    }
    if !lack.is_empty() {
        println!("      missing: {}", join(&lack));
    }
    println!(
        "    Objective-C runtime functions: {} (none declared)",
        runtime.len()
    );
    println!(
        "      {}",
        runtime.iter().cloned().collect::<Vec<_>>().join(", ")
    );
    println!("    other symbols: {} (none declared)", other.len());
    println!(
        "      {}",
        other.iter().cloned().collect::<Vec<_>>().join(", ")
    );
}

fn join(items: &[&String]) -> String {
    items
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Maps the arm64 slice into memory and reports its layout and fixups. Static only.
fn load_ipa(path: &Path) -> Result<(), Box<dyn Error>> {
    let metadata = ipa::inspect_file(path)?;
    let options = butterfly_macho::loader::LoadOptions::default();
    let image = butterfly_macho::loader::map_arm64(&metadata.executable_bytes, &options)
        .map_err(|e| format!("cannot load image: {e}"))?;

    println!("Executable: {}", metadata.executable_path);
    match image.entry_address {
        Some(entry) => println!("Entry point: 0x{entry:x}"),
        None => println!("Entry point: none"),
    }
    println!(
        "Load base: 0x{:x} (preferred 0x{:x})",
        image.load_base, image.preferred_base
    );
    println!("Mapped segments:");
    for seg in &image.segments {
        println!(
            "  {:<12} 0x{:x} ({} bytes)",
            seg.name, seg.address, seg.size
        );
    }
    println!("Rebases applied: {}", image.rebases_applied);
    println!(
        "Binds applied: {}, import stubs: {}",
        image.binds_applied,
        image.stubs.len()
    );
    println!(
        "Symbols the runtime must provide: {}",
        image.unresolved_symbols.join(", ")
    );
    let binary = butterfly_macho::parse(&metadata.executable_bytes)
        .map_err(|e| format!("cannot parse executable: {e}"))?;
    let slice = binary
        .slices
        .iter()
        .find(|s| matches!(s.architecture, butterfly_macho::Architecture::Arm64))
        .ok_or("the executable has no arm64 slice")?;
    let types = butterfly_emu::swift_types::type_descriptors(&image, &slice.sections)?;
    println!("Swift nominal types: {}", types.len());
    for ty in types.iter().take(12) {
        println!("  {:?} {}", ty.kind, ty.name);
    }
    report_frameworks(path, &image.unresolved_symbols)?;
    println!("Static load only; nothing was executed.");
    Ok(())
}

/// Maps the app and runs it on the emulator. Imports without host code stop the run.
/// With `show`, the app stays open in a window and taps are sent back to it.
fn run_ipa(
    path: &Path,
    show: bool,
    tap_titles: &[String],
    type_text: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let metadata = ipa::inspect_file(path)?;
    // Frameworks load first, so the app's imports can be bound to their exports.
    let (frameworks, resolved) = load_frameworks(path)?;
    let options = butterfly_macho::loader::LoadOptions {
        resolved_symbols: resolved,
        ..butterfly_macho::loader::LoadOptions::default()
    };
    let image = butterfly_macho::loader::map_arm64(&metadata.executable_bytes, &options)
        .map_err(|e| format!("cannot load image: {e}"))?;
    let (mut session, report) = butterfly_emu::start_with_frameworks(
        &image,
        &image.stubs,
        butterfly_emu::host::default_host(),
        butterfly_emu::Limits::default(),
        &frameworks,
    )
    .map_err(|e| format!("{e}"))?;

    println!("Executable: {}", metadata.executable_path);
    println!("Frameworks mapped: {}", frameworks.len());
    match &report.stop {
        butterfly_emu::Stop::Returned => println!("Stopped: the entry point returned"),
        butterfly_emu::Stop::UnimplementedImport { symbol, stub, caller } => println!(
            "Stopped: called unimplemented import {symbol} (stub 0x{stub:x}) from 0x{caller:x}"
        ),
        butterfly_emu::Stop::Fault { pc, message } => {
            println!("Stopped: fault at 0x{pc:x}: {message}")
        }
    }
    println!("Host calls: {}", if report.host_calls.is_empty() { "none".into() } else { report.host_calls.join(", ") });
    println!("Final PC: 0x{:x}", report.final_pc);
    if !report.messages.is_empty() {
        println!("Messages sent: {}", report.messages.len());
        let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for message in &report.messages {
            *counts.entry(message.as_str()).or_insert(0) += 1;
        }
        for (message, count) in &counts {
            println!("  {count:>4}x {message}");
        }
    }
    if let Some(text) = type_text {
        let screen = session.screen().ok_or("the app built no window")?;
        let (field, _) = find_text_field(&screen).ok_or("the screen has no text field")?;
        session.set_text(field, text);
        println!("Typed {text:?} into the text field");
    }
    if !tap_titles.is_empty() {
        for title in tap_titles {
            let screen = session.screen().ok_or("the app built no window")?;
            let address = find_button(&screen, title)
                .ok_or_else(|| format!("no button titled {title:?} on the screen"))?;
            println!("Tapping {title:?}");
            let report = session.tap(address)?;
            report_tap(&report);
        }
        if let Some(next) = session.screen() {
            println!("Screen after the taps:");
            print_screen(&next, 0);
        }
    } else if show {
        match session.screen() {
            Some(screen) => {
                print_screen(&screen, 0);
                show_screen(&mut session, screen)?;
            }
            None => println!("The app built no window to show."),
        }
    }
    Ok(())
}

/// The node with this emulated address, searching depth-first.
fn find_node(node: &butterfly_emu::ScreenNode, address: u64) -> Option<&butterfly_emu::ScreenNode> {
    if node.address == address {
        return Some(node);
    }
    node.children.iter().find_map(|child| find_node(child, address))
}

/// The field typing goes to: the focused text field, or else the first one on the screen.
fn text_target(screen: &butterfly_emu::ScreenNode, focused: Option<u64>) -> Option<(u64, String)> {
    match focused.and_then(|address| find_node(screen, address)) {
        Some(node) if node.class == "UITextField" => {
            Some((node.address, node.text.clone().unwrap_or_default()))
        }
        _ => find_text_field(screen),
    }
}

/// The first text field on the screen: its emulated address and the text it holds.
fn find_text_field(node: &butterfly_emu::ScreenNode) -> Option<(u64, String)> {
    if node.class == "UITextField" {
        return Some((node.address, node.text.clone().unwrap_or_default()));
    }
    node.children.iter().find_map(find_text_field)
}

/// The emulated address of the first button with this title, searching depth-first.
fn find_button(node: &butterfly_emu::ScreenNode, title: &str) -> Option<u64> {
    if node.class == "UIButton" && node.text.as_deref() == Some(title) {
        return Some(node.address);
    }
    node.children.iter().find_map(|child| find_button(child, title))
}

/// Prints the app's screen as an indented tree.
fn print_screen(node: &butterfly_emu::ScreenNode, depth: usize) {
    let indent = "  ".repeat(depth);
    let frame = match node.frame {
        Some([x, y, w, h]) => format!(" @({x:.0},{y:.0} {w:.0}x{h:.0})"),
        None => String::new(),
    };
    match &node.text {
        Some(text) => println!("{indent}{} {:?}{frame}", node.class, text),
        None => println!("{indent}{}{frame}", node.class),
    }
    for child in &node.children {
        print_screen(child, depth + 1);
    }
}

/// Builds the core view tree for the app's screen. Also returns the emulated address
/// of each node, so a click on a node can be sent to the app.
fn build_tree(
    screen: &butterfly_emu::ScreenNode,
    focused: Option<u64>,
) -> Result<(butterfly_core::ViewTree, std::collections::HashMap<butterfly_core::ViewId, u64>), Box<dyn Error>> {
    use butterfly_core::{LayoutAttribute, ViewId, ViewKind, ViewTree};

    fn add(
        tree: &mut ViewTree,
        addresses: &mut std::collections::HashMap<ViewId, u64>,
        node: &butterfly_emu::ScreenNode,
        parent_class: Option<&str>,
        focused: Option<u64>,
    ) -> Result<ViewId, Box<dyn Error>> {
        let text = node.text.clone().unwrap_or_default();
        // Radio buttons are plain buttons in the window, so mark them with a circle.
        let text = if parent_class == Some("RadioButton") && node.class == "UIButton" {
            format!("○ {text}")
        } else {
            text
        };
        let kind = match node.class.as_str() {
            "UILabel" => ViewKind::Label { text },
            "UIButton" => ViewKind::Button { title: text },
            // Controls the window cannot draw yet appear as text placeholders.
            // Text fields are clickable so a click can focus them; the cursor shows focus.
            "UITextField" => {
                let is_focused = focused == Some(node.address);
                let shown = if text.is_empty() && !is_focused {
                    "text field".to_string()
                } else {
                    text.clone()
                };
                let cursor = if is_focused { "|" } else { "" };
                ViewKind::Button { title: format!("[{shown}{cursor}]") }
            }
            "UIImageView" => ViewKind::Label { text: "[image]".into() },
            _ => ViewKind::Container,
        };
        let id = tree.create(kind);
        addresses.insert(id, node.address);
        // The app's frame, relative to its superview, becomes absolute constraints. The
        // root keeps the window bounds.
        if let (Some([x, y, w, h]), Some(_)) = (node.frame, parent_class) {
            if w > 0.0 && h > 0.0 {
                tree.set_constraint(id, LayoutAttribute::Leading, x)?;
                tree.set_constraint(id, LayoutAttribute::Top, y)?;
                tree.set_constraint(id, LayoutAttribute::Width, w)?;
                tree.set_constraint(id, LayoutAttribute::Height, h)?;
            }
        }
        for child in &node.children {
            let child = add(tree, addresses, child, Some(node.class.as_str()), focused)?;
            tree.add_subview(id, child)?;
        }
        Ok(id)
    }

    let mut tree = ViewTree::new();
    let mut addresses = std::collections::HashMap::new();
    let root = add(&mut tree, &mut addresses, screen, None, focused)?;
    tree.set_root(root)?;
    Ok((tree, addresses))
}

/// Prints what a tap did, so failures are visible in the terminal.
fn report_tap(report: &butterfly_emu::RunReport) {
    match &report.stop {
        butterfly_emu::Stop::Returned => {}
        butterfly_emu::Stop::UnimplementedImport { symbol, .. } => {
            println!("Tap stopped at unimplemented import {symbol}")
        }
        butterfly_emu::Stop::Fault { message, .. } => println!("Tap stopped: {message}"),
    }
    if !report.messages.is_empty() {
        let shown: Vec<&str> = report.messages.iter().take(8).map(String::as_str).collect();
        println!("Tap sent {} messages: {}", report.messages.len(), shown.join(", "));
    }
}

/// Shows the app's screen in a window. Each tap runs the app's action, then the window
/// is rebuilt from the screen the app leaves behind.
fn show_screen(
    session: &mut butterfly_emu::Session,
    mut screen: butterfly_emu::ScreenNode,
) -> Result<(), Box<dyn Error>> {
    use butterfly_core::{Backend, Event, Rect};

    const WIDTH: u32 = 390;
    const HEIGHT: u32 = 844;
    let bounds = Rect { x: 0.0, y: 0.0, width: WIDTH as f32, height: HEIGHT as f32 };
    let mut backend = butterfly_sdl::SdlBackend::new(
        "Butterfly",
        WIDTH,
        HEIGHT,
        butterfly_sdl::DEFAULT_FONT,
        18,
    )?;
    let mut focused: Option<u64> = None;
    loop {
        let (mut tree, addresses) = build_tree(&screen, focused)?;
        loop {
            tree.layout(bounds)?;
            backend.present(&tree)?;
            let mut tapped = None;
            let mut typed = false;
            let mut focus_changed = false;
            for event in backend.poll_events(&mut tree) {
                match event {
                    Event::Quit => return Ok(()),
                    Event::Tap(id) => {
                        if let Some(address) = addresses.get(&id) {
                            let is_field = find_node(&screen, *address)
                                .is_some_and(|node| node.class == "UITextField");
                            if is_field {
                                focused = Some(*address);
                                focus_changed = true;
                            } else {
                                tapped = Some(*address);
                            }
                        }
                    }
                    Event::Text(ch) => {
                        if let Some((field, mut text)) = text_target(&screen, focused) {
                            text.push(ch);
                            session.set_text(field, &text);
                            typed = true;
                        }
                    }
                    Event::Key { code, down: true } if code == butterfly_core::key::BACKSPACE => {
                        if let Some((field, mut text)) = text_target(&screen, focused) {
                            text.pop();
                            session.set_text(field, &text);
                            typed = true;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(address) = tapped {
                let report = session.tap(address)?;
                report_tap(&report);
                if let Some(next) = session.screen() {
                    screen = next;
                }
                break;
            }
            if typed {
                if let Some(next) = session.screen() {
                    screen = next;
                }
                break;
            }
            if focus_changed {
                break;
            }
        }
    }
}

/// Lists the exports of each embedded framework and the app's unresolved imports they cover.
fn report_frameworks(path: &Path, unresolved: &[String]) -> Result<(), Box<dyn Error>> {
    let frameworks = ipa::embedded_frameworks(path)?;
    if frameworks.is_empty() {
        println!("Embedded frameworks: none");
        return Ok(());
    }
    // Unresolved names are qualified as `library!symbol`; exports are plain symbol names.
    let wanted: HashSet<&str> = unresolved
        .iter()
        .map(|name| name.rsplit('!').next().unwrap_or(name.as_str()))
        .collect();
    for (name, bytes) in &frameworks {
        println!("Embedded {name}:");
        let binary = butterfly_macho::parse(bytes).map_err(|e| format!("cannot parse {name}: {e}"))?;
        let Some(slice) = binary.slices.first() else {
            println!("  no Mach-O image");
            continue;
        };
        let text_base = slice
            .segments
            .iter()
            .find(|segment| segment.name == "__TEXT")
            .map(|segment| segment.vmaddr)
            .unwrap_or(0);
        let trie = slice
            .exports_trie
            .and_then(|(offset, size)| bytes.get(offset as usize..offset as usize + size as usize))
            .unwrap_or(&[]);
        let exports = butterfly_macho::exports::decode(trie).map_err(|e| format!("{name}: {e}"))?;
        let mut satisfied = Vec::new();
        for export in &exports {
            match &export.kind {
                butterfly_macho::exports::ExportKind::Regular { address } => {
                    println!("  export {} at 0x{:x}", export.name, text_base + address)
                }
                other => println!("  export {} ({other:?})", export.name),
            }
            if wanted.contains(export.name.as_str()) {
                satisfied.push(export.name.as_str());
            }
        }
        if satisfied.is_empty() {
            println!("  satisfies none of the app's unresolved imports");
        } else {
            println!("  satisfies app imports: {}", satisfied.join(", "));
        }
    }
    Ok(())
}

/// Framework images are placed here, well clear of the app's own address regions.
const FRAMEWORK_BASE: u64 = 0x0000_4000_0000_0000;
const FRAMEWORK_SPACING: u64 = 0x0100_0000;

/// The exports of a Mach-O binary, read from its export trie.
fn framework_exports(bytes: &[u8]) -> Result<Vec<butterfly_macho::exports::Export>, Box<dyn Error>> {
    let binary = butterfly_macho::parse(bytes).map_err(|e| format!("cannot parse framework: {e}"))?;
    let Some(slice) = binary.slices.first() else {
        return Ok(Vec::new());
    };
    let trie = slice
        .exports_trie
        .and_then(|(offset, size)| bytes.get(offset as usize..offset as usize + size as usize))
        .unwrap_or(&[]);
    Ok(butterfly_macho::exports::decode(trie).map_err(|e| format!("export trie: {e}"))?)
}

/// Maps each embedded framework at its own address. Returns the images and the absolute
/// address of every regular export, keyed by symbol name.
fn load_frameworks(
    path: &Path,
) -> Result<(Vec<butterfly_macho::loader::LoadedImage>, std::collections::HashMap<String, u64>), Box<dyn Error>> {
    let mut images = Vec::new();
    let mut resolved = std::collections::HashMap::new();
    for (index, (name, bytes)) in ipa::embedded_frameworks(path)?.into_iter().enumerate() {
        let options = butterfly_macho::loader::LoadOptions {
            load_address: Some(FRAMEWORK_BASE + index as u64 * FRAMEWORK_SPACING),
            allow_dylib: true,
            ..butterfly_macho::loader::LoadOptions::default()
        };
        let image = butterfly_macho::loader::map_arm64(&bytes, &options)
            .map_err(|e| format!("cannot load {name}: {e}"))?;
        for export in framework_exports(&bytes)? {
            if let butterfly_macho::exports::ExportKind::Regular { address } = export.kind {
                let absolute = image
                    .load_base
                    .wrapping_add(address.wrapping_sub(image.preferred_base));
                resolved.entry(export.name).or_insert(absolute);
            }
        }
        images.push(image);
    }
    Ok((images, resolved))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("butterfly: {e}");
        process::exit(1);
    }
}
