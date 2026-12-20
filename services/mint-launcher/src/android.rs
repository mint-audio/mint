//! What building the Android app needs: Java and Google's Android tools.
//! `mint doctor` puts them in `tools/android` once the owner switches that app on.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

use crate::deps::{self, os, Dep, DepStatus, Exec};
use crate::paths;

/// Google makes these tools for Linux on x86-64 only.
pub const SUPPORTED: bool = cfg!(target_arch = "x86_64");
const UNSUPPORTED: &str = "Android apps can only be built on a computer with an Intel or AMD processor.";
const MISSING: &str = "Android tools are missing: run mint doctor --install";
const MIN_JAVA: u32 = 17;

/// What `apps/mobile` compiles with, from React Native's `gradle/libs.versions.toml` and the defaults of the
/// Android Gradle Plugin it names: modules that choose no build-tools get 35.0.0, and CMake is 3.22.1.
const PACKAGES: [&str; 6] =
    ["platform-tools", "platforms;android-36", "build-tools;36.0.0", "build-tools;35.0.0", "ndk;27.1.12297006", "cmake;3.22.1"];

const JDK: (&str, &str) = (
    "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21.1%2B2/OpenJDK17U-jdk_x64_linux_hotspot_17.0.21.1_2.tar.gz",
    "0b0ac5eab6db6abaec68c9913bcddb31321e5da411c45073d520d9c125e6f7b4",
);
/// The last version that shows Google's licence and waits for an answer. From 23.0 on it installs without asking.
const MANAGER_VERSION: &str = "22.0";
const MANAGER: (&str, &str) = (
    "https://dl.google.com/android/repository/commandlinetools-linux-15859902_latest.zip",
    "4e4c464f145a7512b57d088ac6c278c03c9eea610886b35a5e0804e74eedf583",
);

#[derive(Clone, Debug, Default)]
pub struct Tools {
    pub sdk: Option<PathBuf>,
    pub jdk: Option<PathBuf>,
}

/// Where the tools are, for the builds and for `mint doctor`. `tools` is `<home>/tools`.
pub fn find(tools: &Path) -> Tools {
    let places = |variable: &str, name: &str, usual: &str| {
        let set = std::env::var_os(variable).filter(|dir| !dir.is_empty()).map(PathBuf::from);
        set.into_iter().chain([tools.join("android").join(name), paths::home_dir().join("Android").join(usual)]).collect::<Vec<_>>()
    };
    let mut jdks = places("JAVA_HOME", "jdk", "jdk");
    // /usr/bin/java is a link into the folder that holds all of it.
    jdks.extend(deps::which_native("java").and_then(|java| Some(java.canonicalize().ok()?.parent()?.parent()?.to_path_buf())));
    Tools {
        sdk: best(&places("ANDROID_HOME", "sdk", "Sdk"), |sdk| lacks(sdk).is_empty()),
        jdk: best(&jdks, |jdk| java(jdk).is_some_and(|(major, _)| major >= MIN_JAVA)),
    }
}

/// The first folder that passes the check, else the first there is.
fn best(places: &[PathBuf], check: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let there = || places.iter().filter(|dir| dir.is_dir());
    there().find(|dir| check(dir)).or_else(|| there().next()).cloned()
}

/// The version of a Java that can compile, not only run programs.
fn java(jdk: &Path) -> Option<(u32, String)> {
    if !jdk.join("bin/javac").exists() {
        return None;
    }
    let release = std::fs::read_to_string(jdk.join("release")).ok()?;
    let version = release.lines().find_map(|line| line.strip_prefix("JAVA_VERSION="))?.trim_matches('"').to_string();
    Some((version.split('.').next()?.parse().ok()?, version))
}

fn has(sdk: &Path, package: &str) -> bool {
    sdk.join(package.replace(';', "/")).join("source.properties").exists()
}

/// The packages a build needs that aren't there.
fn lacks(sdk: &Path) -> Vec<&'static str> {
    PACKAGES.into_iter().filter(|package| !has(sdk, package)).collect()
}

impl Tools {
    fn java(&self) -> Option<(u32, String)> {
        self.jdk.as_deref().and_then(java)
    }

    fn java_ok(&self) -> bool {
        self.java().is_some_and(|(major, _)| major >= MIN_JAVA)
    }

    /// Why the Android app can't be built here, if so.
    pub fn missing(&self) -> Option<&'static str> {
        if !SUPPORTED {
            return Some(UNSUPPORTED);
        }
        let ready = self.java_ok() && self.sdk.as_deref().is_some_and(|sdk| lacks(sdk).is_empty());
        (!ready).then_some(MISSING)
    }

    /// Never required: without them only the Android app is not built.
    pub fn check(&self) -> Vec<DepStatus> {
        let status = |dep, place: &Option<PathBuf>, ok: bool, version: String, note: String| DepStatus {
            dep,
            required: false,
            ok,
            version,
            location: place.as_ref().filter(|_| ok).map(|dir| dir.display().to_string()).unwrap_or_default(),
            note,
        };
        if !SUPPORTED {
            return vec![status(Dep::AndroidSdk, &None, false, String::new(), UNSUPPORTED.into())];
        }
        let java = self.java().map(|(_, version)| version);
        let java_note = match &java {
            Some(version) => format!("{version} is too old; the Android app can't be built"),
            None => "not installed; the Android app can't be built".into(),
        };
        let lacks = self.sdk.as_deref().map(lacks);
        let sdk_note = match &lacks {
            Some(lacks) => format!("the Android app can't be built without {}", lacks.join(", ")),
            None => "not installed; the Android app can't be built".into(),
        };
        vec![
            status(Dep::AndroidJava, &self.jdk, self.java_ok(), java.unwrap_or_default(), java_note),
            status(Dep::AndroidSdk, &self.sdk, lacks.is_some_and(|lacks| lacks.is_empty()), "installed".into(), sdk_note),
        ]
    }
}

pub fn jdk_dir(tools: &Path) -> PathBuf {
    tools.join("android/jdk")
}

pub fn sdk_dir(tools: &Path) -> PathBuf {
    tools.join("android/sdk")
}

/// Shows how far it is, as these are big.
fn fetch(exec: &mut dyn Exec, (url, sha256): (&str, &str), to: &Path) -> Result<()> {
    let args = ["--proto", "=https", "--tlsv1.2", "-fL", "--progress-bar", "--retry", "5", "-o"];
    let mut args: Vec<_> = args.iter().map(os).collect();
    args.extend([os(to), os(url)]);
    exec.run(OsStr::new("curl"), &args, false)?;
    deps::verify_sha256(exec, to, sha256)
}

pub fn install_jdk(exec: &mut dyn Exec, stage: &Path, tools: &Path) -> Result<()> {
    let (file, new, dest) = (stage.join("jdk.tar.gz"), stage.join("jdk"), jdk_dir(tools));
    fetch(exec, JDK, &file)?;
    std::fs::create_dir(&new)?;
    exec.run(OsStr::new("tar"), &[os("-xzf"), os(&file), os("-C"), os(&new), os("--strip-components=1")], false)?;
    ensure!(java(&new).is_some(), "the download holds no Java compiler");
    std::fs::create_dir_all(tools.join("android"))?;
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    Ok(std::fs::rename(&new, &dest)?)
}

/// Google's own installer gets everything, so this folder is always complete by itself.
pub fn install_sdk(exec: &mut dyn Exec, stage: &Path, tools: &Path) -> Result<()> {
    let sdk = sdk_dir(tools);
    let accepted = || sdk.join("licenses/android-sdk-license").exists();
    if !accepted() && !exec.can_answer() {
        bail!("Google asks you to read and accept its licence first. Run `mint doctor --install` in a terminal, without --yes");
    }
    let jdk = find(tools).jdk.filter(|jdk| java(jdk).is_some_and(|(major, _)| major >= MIN_JAVA)).context("Java is not installed")?;
    let manager = sdk.join("cmdline-tools").join(MANAGER_VERSION);
    if !manager.exists() {
        let file = stage.join("tools.zip");
        fetch(exec, MANAGER, &file)?;
        zip::ZipArchive::new(std::fs::File::open(&file)?)?.extract(stage)?;
        std::fs::create_dir_all(sdk.join("cmdline-tools"))?;
        std::fs::rename(stage.join("cmdline-tools"), &manager)?;
    }
    let mut java_home = os("JAVA_HOME=");
    java_home.push(&jdk);
    let mut args = vec![java_home, os(manager.join("bin/sdkmanager"))];
    args.extend(PACKAGES.iter().map(os));
    if !accepted() {
        println!("  Google shows its licence now. Read it and answer y to accept it.");
    }
    exec.run(OsStr::new("env"), &args, false)?;
    // It calls it a success when somebody says no.
    ensure!(accepted(), "Google's licence was not accepted, so nothing was installed");
    ensure!(lacks(&sdk).is_empty(), "not everything was downloaded; run `mint doctor --install` again");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::io::Write;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mint android's {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stage")).unwrap();
        dir
    }

    fn put(file: PathBuf, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn put_jdk(dir: &Path, version: &str) {
        put(dir.join("bin/javac"), "");
        put(dir.join("release"), &format!("IMPLEMENTOR=\"x\"\nJAVA_VERSION=\"{version}\"\n"));
    }

    fn put_packages(sdk: &Path, packages: &[&str]) {
        for package in packages {
            put(sdk.join(package.replace(';', "/")).join("source.properties"), "");
        }
    }

    /// Pretends to download and install; the owner answers the licence with `accepts`.
    struct Pretend {
        ran: Vec<String>,
        somebody: bool,
        accepts: bool,
    }

    impl Exec for Pretend {
        fn run(&mut self, program: &OsStr, args: &[OsString], root: bool) -> Result<()> {
            assert!(!root, "nothing here needs sudo");
            self.ran.push(program.to_string_lossy().into_owned());
            let after = |flag: &str| PathBuf::from(&args[args.iter().position(|arg| arg == flag).unwrap() + 1]);
            match self.ran.last().unwrap().as_str() {
                "curl" => {
                    let mut zip = zip::ZipWriter::new(std::fs::File::create(after("-o"))?);
                    zip.start_file("cmdline-tools/bin/sdkmanager", zip::write::SimpleFileOptions::default().unix_permissions(0o755))?;
                    zip.write_all(b"#!")?;
                    zip.finish()?;
                }
                "tar" => put_jdk(&after("-C"), "17.0.21.1"),
                "env" if self.accepts => {
                    let manager = PathBuf::from(&args[1]);
                    assert!(crate::proc::is_executable(&manager));
                    let sdk = manager.ancestors().nth(4).unwrap();
                    put(sdk.join("licenses/android-sdk-license"), "");
                    let packages: Vec<_> = args[2..].iter().map(|arg| arg.to_str().unwrap()).collect();
                    put_packages(sdk, &packages);
                }
                _ => {}
            }
            Ok(())
        }
        fn output(&mut self, _: &OsStr, args: &[OsString]) -> Result<String> {
            let jdk = args[1].to_string_lossy().ends_with("jdk.tar.gz");
            Ok(if jdk { JDK.1 } else { MANAGER.1 }.into())
        }
        fn can_answer(&self) -> bool {
            self.somebody
        }
    }

    #[test]
    fn the_first_folder_that_can_build_wins() {
        let root = scratch("places");
        let places = [root.join("half"), root.join("builds")];
        let choose = || best(&places, |sdk| lacks(sdk).is_empty());
        assert_eq!(choose(), None);
        put_packages(&places[0], &PACKAGES[1..]);
        assert_eq!(choose().as_ref(), Some(&places[0]));
        assert_eq!(lacks(&places[0]), [PACKAGES[0]]);
        put_packages(&places[1], &PACKAGES);
        assert_eq!(choose().as_ref(), Some(&places[1]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_tools_are_named() {
        let root = scratch("missing");
        let mut tools = Tools { sdk: Some(root.join("sdk")), jdk: Some(root.join("jdk")) };
        assert_eq!(Tools::default().missing(), Some(MISSING));
        put_jdk(&root.join("jdk"), "11.0.2");
        put_packages(&root.join("sdk"), &PACKAGES[..5]);
        let notes: Vec<_> = tools.check().into_iter().map(|status| (status.ok, status.note)).collect();
        assert!(notes[0].1.starts_with("11.0.2 is too old") && notes[1].1.ends_with("without cmake;3.22.1"), "{notes:?}");
        assert!(notes.iter().all(|(ok, _)| !ok));
        put_jdk(&root.join("jdk"), "25");
        put_packages(&root.join("sdk"), &PACKAGES);
        assert_eq!(tools.missing(), None);
        // Java that only runs programs can't build.
        std::fs::remove_file(root.join("jdk/bin/javac")).unwrap();
        assert_eq!(tools.missing(), Some(MISSING));
        tools.jdk = None;
        assert_eq!(tools.missing(), Some(MISSING));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_of_google_s_is_installed_before_the_owner_says_yes() {
        let root = scratch("install");
        let (stage, tools) = (root.join("stage"), root.join("tools"));
        let mut exec = Pretend { ran: vec![], somebody: false, accepts: false };
        install_jdk(&mut exec, &stage, &tools).unwrap();
        assert!(java(&jdk_dir(&tools)).is_some());

        exec.ran.clear();
        let error = install_sdk(&mut exec, &stage, &tools).unwrap_err().to_string();
        assert!(error.contains("in a terminal") && exec.ran.is_empty(), "{error}");
        exec.somebody = true;
        let error = install_sdk(&mut exec, &stage, &tools).unwrap_err().to_string();
        assert!(error.contains("not accepted"), "{error}");
        assert_eq!(exec.ran, ["curl", "env"]);

        // Google's installer is there already, and once accepted nobody is asked again.
        exec.accepts = true;
        install_sdk(&mut exec, &stage, &tools).unwrap();
        exec.somebody = false;
        install_sdk(&mut exec, &stage, &tools).unwrap();
        assert_eq!(exec.ran, ["curl", "env", "env", "env"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Another React Native may want other versions: look in its `gradle/libs.versions.toml`, then change both.
    #[test]
    fn the_versions_are_those_of_the_app() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/mobile/package-lock.json");
        let lock: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let version = lock["packages"]["node_modules/react-native"]["version"].as_str().unwrap();
        assert!(version.starts_with("0.83."), "check PACKAGES for React Native {version}");
    }
}
