//! Tests of replacing the app on macOS. For its tests, this is a part of
//! src/update/updater.rs.

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::super::super::app::{self, Like};
use super::super::super::install::macos::{App, can_be_replaced};
use super::*;

#[test]
fn an_app_that_cannot_be_replaced_is_left_alone() {
    let place = Place::new();
    let yagura = place.yagura();
    let app = |folder: &str| {
        let app = place.folder.join(folder).join("yagura.app");
        fs::create_dir_all(&app).unwrap();
        app
    };
    let possible = |app: &Path| can_be_replaced(app, &yagura.store);
    assert!(possible(&app("Applications")));
    assert!(!possible(&place.folder.join("nowhere/yagura.app")));
    // macOS shows an app that was not moved after downloading it in a place like this.
    assert!(!possible(&app("AppTranslocation/6F1C/d")));

    // As /Applications is for users that are not administrators.
    let folder = app("Shared");
    let set = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let shared = folder.parent().unwrap();
    set(shared, 0o555).unwrap();
    assert!(!possible(&folder));
    set(shared, 0o755).unwrap();
    // Or as an app that somebody else has put there.
    set(&folder, 0o555).unwrap();
    assert!(!possible(&folder));
    // On another volume.
    assert!(!possible(Path::new("/dev")));
}

#[test]
fn an_app_that_needs_a_newer_macos_is_not_for_this_one() {
    let runs = |app: &str, system: &str| {
        let requirement = app::requirement(&app::runs_on(system)).unwrap();
        app::satisfies(Path::new(app), &requirement)
    };
    // Comes with macOS, and needs just that one.
    let calculator = "/System/Applications/Calculator.app";
    let read = |key: &str| {
        let info = format!("{calculator}/Contents/Info.plist");
        let mut plutil = Command::new("/usr/bin/plutil");
        let output = plutil.args(["-extract", key, "raw", "-o", "-", &info]).output().unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    let needed = read("LSMinimumSystemVersion");
    println!("needs {needed}, this is {:?}", app::system_version());
    let major: u32 = needed.split('.').next().unwrap().parse().unwrap();
    assert!(major > 10);
    let (next, before) = (format!("{}.0", major + 1), format!("{}.9", major - 1));
    for system in [needed.clone(), format!("{needed}.1"), next, "100.0".into()] {
        assert!(runs(calculator, &system), "{system}");
    }
    for system in [before, "9.0".into(), "10.15.7".into()] {
        assert!(!runs(calculator, &system), "{system}");
    }
    assert!(runs(calculator, &app::system_version().unwrap()));
}

/// The version 0.2.0 of yagura as everybody gets it.
fn published() -> Vec<u8> {
    let github = Server::github();
    let mut contents = Vec::new();
    let url = github.file(v("0.2.0"), "yagura-macos.zip");
    let result = github.fetch(&url, 8_604_635, 300, |part| {
        contents.extend(part);
        Ok(())
    });
    assert_eq!(result, Ok(()));
    let sum = crate::signature::sha256(&contents).unwrap();
    assert_eq!(sum[..4], [0xa8, 0xb5, 0xf4, 0xfb]);
    contents
}

fn run(program: &str, arguments: &[&Path]) {
    let status = Command::new(program).args(arguments).status().unwrap();
    assert!(status.success(), "{program} {arguments:?}");
}

/// Signed by the developer of yagura and checked by Apple, which nobody can do in a
/// test. So this takes a release that is out.
#[test]
#[ignore = "needs the network"]
fn only_the_published_app_takes_the_place_of_the_old_one() {
    let place = Place::new();
    let zip = published();
    let folder = |name: &str| {
        let folder = place.folder.join(name);
        fs::create_dir_all(&folder).unwrap();
        folder
    };
    let path = |text: &'static str| Path::new(text);
    fs::write(folder("tools").join("real.zip"), &zip).unwrap();
    let real = place.folder.join("tools/real/yagura.app");
    run(
        "/usr/bin/ditto",
        &[path("-x"), path("-k"), &place.folder.join("tools/real.zip"), real.parent().unwrap()],
    );
    // Copies of it with something wrong.
    let copy = |name: &str| {
        let app = folder(&format!("tools/{name}")).join("yagura.app");
        run("/usr/bin/ditto", &[&real, &app]);
        app
    };
    let zipped = |app: &Path| {
        let zip = app.with_extension("zip");
        let arguments = ["-c", "-k", "--keepParent"].map(Path::new);
        run("/usr/bin/ditto", &[&arguments[..], &[app, &zip]].concat());
        fs::read(zip).unwrap()
    };
    let changed = copy("changed");
    let info = changed.join("Contents/Info.plist");
    let text = fs::read_to_string(&info).unwrap();
    fs::write(&info, text.replace("0.2.0", "0.4.0")).unwrap();
    let ad_hoc = copy("ad-hoc");
    run("/usr/bin/codesign", &[path("--force"), path("--sign"), path("-"), &ad_hoc]);
    let other_name = folder("tools/other").join("other.app");
    run("/usr/bin/ditto", &[&real, &other_name]);

    assert!(app::is_from_a_developer(&real));
    assert!(!app::is_from_a_developer(&ad_hoc) && !app::is_from_a_developer(&changed));
    assert!(!app::is_from_a_developer(path("/System/Applications/Calculator.app")));
    assert!(app::is_version_of(&real, &Like::App(real.clone()), v("0.2.0")));
    // This test is not signed by the developer. Neither is a yagura built at home.
    assert!(!app::is_version_of(&real, &Like::Running, v("0.2.0")));
    assert!(!app::is_version_of(&real, &Like::App(ad_hoc.clone()), v("0.2.0")));
    let other = Like::App("/System/Applications/Calculator.app".into());
    assert!(!app::is_version_of(&real, &other, v("0.2.0")));

    // What is installed: a folder with something in it that shows whether it is still there.
    let bundle = folder("Applications").join("yagura.app");
    let is_old = || bundle.join("old").exists() && !bundle.join("Contents").exists();
    let yagura = |contents: &[u8], version: &str| {
        let _ = fs::remove_dir_all(&bundle);
        fs::create_dir(&bundle).unwrap();
        fs::write(bundle.join("old"), "").unwrap();
        place.put_release(version, contents);
        let installed = App { bundle: bundle.clone(), like: Like::App(real.clone()) };
        Updater { installed: Some(Box::new(installed)), ..place.yagura_of("0.1.0", true) }
    };
    let app = App { bundle: bundle.clone(), like: Like::App(real.clone()) };

    // All of these have a list that is right. So this is about the app alone.
    for (what, contents, version) in [
        ("changed", zipped(&changed), "0.4.0"),
        ("changed, and with its old version", zipped(&changed), "0.2.0"),
        ("signed by nobody", zipped(&ad_hoc), "0.2.0"),
        ("another version than the list says", zip.clone(), "0.4.0"),
        ("another name", zipped(&other_name), "0.2.0"),
        ("no archive", b"hello".to_vec(), "0.2.0"),
        ("half an archive", zip[..zip.len() / 2].to_vec(), "0.2.0"),
    ] {
        let yagura = yagura(&contents, version);
        assert_eq!(yagura.look(Mode::Auto, NOW), Err(Failure::App), "{what}");
        assert!(place.left().is_empty(), "{what}");
        // And if it was right when it was downloaded, but is not any more.
        let folder = yagura.store.unfinished().unwrap();
        let file = Checked { path: "/nowhere".into(), contents };
        let result = app.replace(&file, v(version), &folder, |_| panic!("{what}"));
        assert_eq!(result, Err(Failure::App), "{what}");
        assert!(is_old(), "{what}");
    }

    // The right one, and it is what `codesign` takes for right as well.
    let old = yagura(&zip, "0.2.0");
    assert_eq!(old.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.2.0"))));
    assert!(is_old());
    assert_eq!(old.finish(old.store.enter().unwrap(), Mode::Auto, false), Ok(true));
    assert!(!is_old());
    run("/usr/bin/codesign", &[path("--verify"), path("--deep"), path("--strict"), &bundle]);
    assert!(app::is_version_of(&bundle, &Like::App(real.clone()), v("0.2.0")));
    // The old one, which may still run, goes when the new one is there.
    assert_eq!(place.left().len(), 2);
    assert!(place.folder.join("state/updates/old/app/yagura.app/old").exists());
    assert_eq!(place.yagura_of("0.2.0", true).settle(), Ok(Settled::Updated(v("0.2.0"))));
    assert!(place.left().is_empty());

    // Somebody puts another file in the place of the one that was checked. What was
    // checked is installed.
    let yagura_ = yagura(&zip, "0.2.0");
    assert_eq!(yagura_.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.2.0"))));
    let (_, file) = yagura_.ready().unwrap();
    fs::write(&file.path, zipped(&changed)).unwrap();
    let unfinished = yagura_.store.unfinished().unwrap();
    assert_eq!(app.replace(&file, v("0.2.0"), &unfinished, |_| {}), Ok(()));
    assert!(app::is_version_of(&bundle, &Like::App(real.clone()), v("0.2.0")));
    drop(unfinished);

    // Somebody changes the new app after it was checked, just before it is in place: the
    // old one is back.
    for n in 0..2 {
        let yagura = yagura(&zip, "0.2.0");
        let unfinished = yagura.store.unfinished().unwrap();
        let result = app.replace(&file, v("0.2.0"), &unfinished, |new| match n {
            0 => fs::write(new.join("Contents/MacOS/yagura"), "something else").unwrap(),
            _ => {
                fs::remove_dir_all(new).unwrap();
                run("/usr/bin/ditto", &[&changed, new]);
            }
        });
        assert_eq!(result, Err(Failure::App));
        assert!(is_old());
    }
    // Or it goes away, so there is nothing to change places with.
    let yagura = yagura(&zip, "0.2.0");
    let unfinished = yagura.store.unfinished().unwrap();
    let result =
        app.replace(&file, v("0.2.0"), &unfinished, |new| fs::remove_dir_all(new).unwrap());
    assert_eq!(result, Err(Failure::Disk(std::io::ErrorKind::NotFound)));
    assert!(is_old());
}
