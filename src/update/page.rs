//! Opens the page of a release in the browser of the user.

use super::Version;
use crate::browser::Address;

const RELEASES: &str = "https://github.com/tattsun/yagura/releases";

/// Of this version, or else of the latest one.
pub fn open(version: Option<Version>) {
    if let Some(page) = page(version) {
        page.open();
    }
}

fn page(version: Option<Version>) -> Option<Address> {
    Address::new(&match version {
        Some(version) => format!("{RELEASES}/tag/v{version}"),
        None => format!("{RELEASES}/latest"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_version_has_a_page() {
        for version in [None, Version::new("0.4.0"), Version::new("0.4.0-rc1")] {
            assert!(page(version).is_some());
        }
    }
}
