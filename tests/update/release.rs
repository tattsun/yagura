//! Runs the steps of release.yml that make the list of a release, as they are in the
//! file, and reads the result as an installed version does. The keys are made for each
//! run and thrown away. For its tests, this is a part of src/update.rs.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[cfg(target_os = "macos")]
use super::{PublicKey, Release, Version, read_as, signed_by};

const WORKFLOW: &str = include_str!("../../.github/workflows/release.yml");

/// An empty folder that goes away at the end: the one where a job runs.
struct Job(PathBuf);

impl Drop for Job {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Outcome {
    worked: bool,
    log: String,
    /// What the step hands on to other ones.
    outputs: String,
}

impl Job {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("yagura-job-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("temp")).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn run(&self, step: &str, variables: &[(&str, &str)]) -> Outcome {
        let after = |text: &'static str, mark: &str| text.split_once(mark).expect("a step").1;
        let script = after(after(WORKFLOW, &format!("- name: {step}\n")), "        run: |\n");
        let script: Vec<&str> = script
            .lines()
            .take_while(|line| line.is_empty() || line.starts_with("          "))
            .map(|line| line.get(10..).unwrap_or(""))
            .collect();
        let outputs = self.0.join("temp/outputs");
        fs::write(&outputs, "").unwrap();
        let path = std::env::var("PATH").unwrap();
        // As GitHub runs `shell: bash`.
        let output = Command::new("bash")
            .args(["--noprofile", "--norc", "-eo", "pipefail", "-c", &script.join("\n")])
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", self.0.join("bin").display().to_string() + ":" + &path)
            .env("RUNNER_TEMP", self.0.join("temp"))
            .env("GITHUB_OUTPUT", &outputs)
            .envs(variables.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let log = [output.stdout, output.stderr].concat();
        Outcome {
            worked: output.status.success(),
            log: String::from_utf8(log).unwrap(),
            outputs: fs::read_to_string(outputs).unwrap(),
        }
    }
}

/// The keys come out of the file as the app has them, and `none` if there are none.
#[test]
fn the_signing_job_gets_the_keys_of_the_app() {
    let job = Job::new("keys");
    let keys = [include_str!("test-key-1.pub.pem"), include_str!("test-key-2.pub.pem")];
    for (file, expected) in [
        ("# None.\n".to_string(), "none\n".to_string()),
        (format!("# One\n{}# Spare\n{}\n", keys[0], keys[1]), keys.concat()),
        (super::KEYS.into(), super::keys_in(super::KEYS).join("\n") + "\n"),
    ] {
        job.write("src/update-keys.pem", file);
        let outcome = job.run("Read the public keys for updates", &[]);
        assert!(outcome.worked, "{}", outcome.log);
        let expected = format!("keys<<END_OF_THE_KEYS\n{expected}END_OF_THE_KEYS\n");
        assert_eq!(outcome.outputs, expected);
    }
    fs::remove_file(job.0.join("src/update-keys.pem")).unwrap();
    assert!(!job.run("Read the public keys for updates", &[]).worked);
}

/// Without the mark, nobody would ever get an update. With it in a build that is not for
/// a tag, somebody's own yagura would be replaced.
#[test]
fn only_a_build_for_a_tag_updates_itself() {
    let mark = "\nenv:\n  YAGURA_RELEASE: \
        ${{ startsWith(github.ref, 'refs/tags/v') && github.ref_name || '' }}\n";
    assert_eq!(WORKFLOW.matches(mark).count(), 1);
    assert_eq!(WORKFLOW.matches("YAGURA_RELEASE").count(), 1);
    assert!(WORKFLOW.contains("cargo build --release"));
}

/// A private key that `openssl` has just made, and its public half.
#[cfg(target_os = "macos")]
fn new_key(options: &[&str]) -> (String, String) {
    let openssl = |arguments: &[&str], input: &str| {
        use std::io::Write;
        let mut openssl = Command::new("/usr/bin/openssl")
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        openssl.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let output = openssl.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let private = openssl(&[&["genrsa"], options, &["3072"]].concat(), "");
    let public = openssl(&["rsa", "-passin", "pass:secret", "-pubout"], &private);
    (private, public)
}

#[cfg(target_os = "macos")]
const LIST_STEP: &str = "List the files for updates";

/// Runs the step and makes sure that no part of the private key is left anywhere.
#[cfg(target_os = "macos")]
fn make_list(job: &Job, tag: &str, key: &str, public: &str, windows: (&str, &str)) -> Outcome {
    let _ = fs::remove_file(job.0.join("yagura-update.txt"));
    let outcome = job.run(LIST_STEP, &[
        ("GITHUB_REF_NAME", tag),
        ("UPDATE_KEY", key),
        ("PUBLIC_KEYS", public),
        ("WINDOWS_SIZE", windows.0),
        ("WINDOWS_SHA256", windows.1),
    ]);
    let mut left = outcome.log.clone().into_bytes();
    for folder in [job.0.clone(), job.0.join("temp")] {
        for file in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
            if file.is_file() {
                left.extend(fs::read(file).unwrap());
            }
        }
    }
    let left = String::from_utf8_lossy(&left);
    assert!(!left.contains("PRIVATE KEY"), "{left}");
    for line in key.lines().filter(|line| line.len() > 20) {
        assert!(!left.contains(line.trim_end()), "the key is still there");
    }
    outcome
}

#[cfg(target_os = "macos")]
const WINDOWS: (&str, &str) =
    ("11", "6de6efacae914570714d682846ecc0ddcbfccca3576b30c7d2f47c443ef8e7ae");

#[cfg(target_os = "macos")]
fn job_with_the_app(name: &str) -> Job {
    let job = Job::new(name);
    job.write("yagura-macos.zip", "for macOS");
    job
}

#[cfg(target_os = "macos")]
#[test]
fn installed_versions_take_the_list_of_a_release() {
    let job = job_with_the_app("signs");
    let (first, spare) = (new_key(&[]), new_key(&[]));
    let public = format!("{}{}", first.1, spare.1);
    let public = public.trim_end();
    let read = |list: &[u8], file: &str| -> Release {
        let running = Version::new("0.3.0").unwrap();
        let keys = super::keys_in(public);
        assert_eq!(keys.iter().filter(|key| PublicKey::from_pem(key).is_some()).count(), 2);
        let genuine = |text: &[u8], signature: &_| signed_by(&keys, text, signature);
        read_as(list, file, running, genuine).unwrap().unwrap()
    };
    // The spare one takes over if the first one is lost. Pasted on Windows, a key may
    // have other line endings.
    for key in [&first.0, &spare.0, &first.0.replace('\n', "\r\n")] {
        let outcome = make_list(&job, "v0.4.0", key, public, WINDOWS);
        assert!(outcome.worked, "{}", outcome.log);
        let list = fs::read(job.0.join("yagura-update.txt")).unwrap();
        let mac = read(&list, "yagura-macos.zip");
        let windows = read(&list, "yagura-windows-setup.exe");
        assert!(mac.is(b"for macOS") && windows.is(b"for Windows"));
        assert_eq!(mac.version, Version::new("0.4.0").unwrap());
        let sha256: String =
            crate::signature::sha256(&list).unwrap().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(outcome.outputs, format!("sha256={sha256}\n"));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_release_has_a_list_only_when_it_should() {
    let job = job_with_the_app("none");
    let key = new_key(&[]);
    // The app has no key, whether there is a secret already or not. And a pre-release.
    for (tag, private, public, message) in [
        ("v0.4.0", "", "none", "No yagura-update.txt"),
        ("v0.4.0", &key.0, "none", "No yagura-update.txt"),
        ("v0.4.0-rc1", &key.0, key.1.trim_end(), "UPDATE_KEY works"),
    ] {
        let outcome = make_list(&job, tag, private, public, WINDOWS);
        assert!(outcome.worked && outcome.log.contains(message), "{}", outcome.log);
        assert_eq!(outcome.outputs, "sha256=none\n");
        assert!(!job.0.join("yagura-update.txt").exists());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_release_stops_if_it_cannot_be_signed() {
    let job = job_with_the_app("stops");
    let (key, other) = (new_key(&[]), new_key(&[]));
    let locked = new_key(&["-aes256", "-passout", "pass:secret"]);
    let hash = WINDOWS.1;
    let stops = |tag, private: &str, public: &str, windows, message| {
        let outcome = make_list(&job, tag, private, public.trim_end(), windows);
        assert!(!outcome.worked && outcome.log.contains(message), "{message}: {}", outcome.log);
        assert_eq!(outcome.outputs, "");
        assert!(!job.0.join("yagura-update.txt").exists());
    };
    for tag in ["v0.4.0", "v0.4.0-rc1"] {
        stops(tag, "", &key.1, WINDOWS, "UPDATE_KEY secret is not set");
        stops(tag, &other.0, &key.1, WINDOWS, "none of the public keys");
        stops(tag, "something", &key.1, WINDOWS, "not a private RSA key");
        stops(tag, &key.1, &key.1, WINDOWS, "not a private RSA key");
        stops(tag, &locked.0, &locked.1, WINDOWS, "not a private RSA key");
        // Something between the jobs has gone wrong.
        stops(tag, &key.0, "", WINDOWS, "check-tag has not said");
    }
    for windows in [("", hash), ("0", hash), ("104857601", hash), ("1 1", hash), ("11", "")] {
        let message = "Bad size or checksum of yagura-windows-setup.exe";
        stops("v0.4.0", &key.0, &key.1, windows, message);
    }
    stops("v0.4.0", &key.0, &key.1, ("11", &hash[1..]), "Bad size or checksum");
    stops("main", &key.0, &key.1, WINDOWS, "Not a version");
    job.write("yagura-macos.zip", "");
    stops("v0.4.0", &key.0, &key.1, WINDOWS, "Bad size or checksum of yagura-macos.zip");
    fs::remove_file(job.0.join("yagura-macos.zip")).unwrap();
    stops("v0.4.0", &key.0, &key.1, WINDOWS, "");
}

/// The job that publishes runs on Linux. It takes all files that the other jobs have
/// made, and no others. It takes the list along, or nothing if the signing job has said
/// so.
#[cfg(target_os = "linux")]
#[test]
fn the_list_is_published_with_the_files() {
    use std::os::unix::fs::PermissionsExt;

    let job = Job::new("publish");
    // Instead of GitHub's program, which nothing here should ever call.
    job.write("bin/gh", "#!/bin/sh\nprintf '%s\\n' \"$@\" >arguments\n");
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(job.0.join("bin/gh"), executable).unwrap();
    let sum = |file: PathBuf| {
        let output = Command::new("sha256sum").arg(file).output().unwrap();
        String::from_utf8(output.stdout).unwrap()[..64].to_string()
    };
    let files = [
        ("MACOS_SHA256", "dist/yagura-macos.zip"),
        ("WINDOWS_SHA256", "dist/yagura-windows-setup.exe"),
        ("X86_64_DEB", "dist/yagura-linux-x86_64.deb"),
        ("X86_64_TAR", "dist/yagura-linux-x86_64.tar.gz"),
        ("ARM64_DEB", "dist/yagura-linux-arm64.deb"),
        ("ARM64_TAR", "dist/yagura-linux-arm64.tar.gz"),
    ];
    let made = files.map(|(variable, file)| {
        job.write(file, file);
        (variable, sum(job.0.join(file)))
    });
    job.write("dist/yagura-update.txt", "the list");
    let list = sum(job.0.join("dist/yagura-update.txt"));
    // With one of the others replaced, if there is one.
    let verify_with = |list: &str, other: Option<(usize, &str)>| {
        let mut sums: Vec<_> = made.iter().map(|(variable, sum)| (*variable, &**sum)).collect();
        if let Some((index, sum)) = other {
            sums[index].1 = sum;
        }
        sums.push(("LIST_SHA256", list));
        job.run("Verify checksums", &sums).worked
    };
    let verify = |list: &str| verify_with(list, None);
    // Nothing that is missing or wrong passes for "there is none".
    assert!(!verify("") && !verify("None") && !verify(&made[0].1));
    for index in 0..files.len() {
        assert!(!verify_with("none", Some((index, ""))));
        assert!(!verify_with("none", Some((index, "none"))));
        assert!(!verify_with("none", Some((index, &list))));
    }

    for (list, expected) in [("none", false), (&*list, true)] {
        assert!(verify(list));
        let sums = fs::read_to_string(job.0.join("dist/SHA256SUMS.txt")).unwrap();
        assert_eq!(sums.contains("yagura-update.txt"), expected);
        assert_eq!(sums.lines().count(), files.len() + usize::from(expected));
        let publish = [
            ("LIST_SHA256", list),
            ("GITHUB_REF_NAME", "v0.4.0"),
            ("GH_REPO", "me/app"),
            ("ATTESTED", "true"),
        ];
        let outcome = job.run("Publish release", &publish);
        assert!(outcome.worked, "{}", outcome.log);
        let arguments = fs::read_to_string(job.0.join("arguments")).unwrap();
        assert!(arguments.starts_with("release\ncreate\nv0.4.0\n--verify-tag\n--latest\n"));
        let published: Vec<_> =
            arguments.lines().filter(|line| line.starts_with("dist/")).collect();
        let mut all = files.map(|(_, file)| file).to_vec();
        all.push("dist/SHA256SUMS.txt");
        all.extend(expected.then_some("dist/yagura-update.txt"));
        assert_eq!(published, all);
    }
}
