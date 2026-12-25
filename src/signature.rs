//! Whether something was signed with a key, and SHA-256. macOS and Windows both
//! come with that, so there is no cryptography of our own here, only the way to
//! ask for it: Security.framework and CommonCrypto on macOS, CNG on Windows.
//!
//! The signatures are RSA with 3072 bits, PKCS #1 v1.5 and SHA-256. Of what both
//! systems know, that is the one whose signatures `openssl` writes in the form
//! that both of them read.

/// Of a key, and so of its signatures, in bytes.
const SIZE: usize = 3072 / 8;

/// What is before and after the modulus of a public key with that size and the
/// exponent 65537, the only one that `openssl` makes by default. A key of
/// another kind does not have it. The parts are DER, a header that says "RSA"
/// and then the key as PKCS #1 has it, which is what macOS wants.
const HEADER: [u8; 24] = [
    0x30, 0x82, 0x01, 0xa2, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01,
    0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x8f, 0x00,
];
const BEFORE_MODULUS: [u8; 9] = [0x30, 0x82, 0x01, 0x8a, 0x02, 0x82, 0x01, 0x81, 0x00];
const EXPONENT: [u8; 3] = [0x01, 0x00, 0x01];
const BEFORE_EXPONENT: [u8; 2] = [0x02, 0x03];

pub type Signature = [u8; SIZE];

#[cfg(target_os = "macos")]
pub use imp::{Owned, Ref};

#[derive(PartialEq)]
pub struct PublicKey {
    modulus: [u8; SIZE],
}

impl PublicKey {
    /// From what `openssl rsa -pubout` writes. None if it is anything else than
    /// an RSA key of the right size.
    pub fn from_pem(pem: &str) -> Option<Self> {
        let mut lines = pem.lines();
        (lines.next()? == "-----BEGIN PUBLIC KEY-----").then_some(())?;
        let mut text = String::new();
        loop {
            match lines.next()? {
                "-----END PUBLIC KEY-----" => break,
                line => text.push_str(line),
            }
        }
        let der = base64(&text)?;
        let modulus = der
            .strip_prefix(&HEADER)?
            .strip_prefix(&BEFORE_MODULUS)?
            .strip_suffix(&EXPONENT)?
            .strip_suffix(&BEFORE_EXPONENT)?;
        Some(Self { modulus: modulus.try_into().ok()? })
    }

    /// As in PKCS #1.
    #[cfg(any(target_os = "macos", test))]
    fn pkcs1(&self) -> Vec<u8> {
        [&BEFORE_MODULUS[..], &self.modulus, &BEFORE_EXPONENT, &EXPONENT].concat()
    }

    /// As a BCRYPT_RSAKEY_BLOB, with its six numbers in front.
    #[cfg(any(windows, test))]
    fn blob(&self) -> Vec<u8> {
        const RSA1: u32 = u32::from_le_bytes(*b"RSA1");
        let numbers = [RSA1, 8 * SIZE as u32, EXPONENT.len() as u32, SIZE as u32, 0, 0];
        let mut blob: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        blob.extend(EXPONENT);
        blob.extend(self.modulus);
        blob
    }

    /// Whether `signature` is one of this key for `message`. If the system
    /// cannot tell, it is not.
    pub fn has_signed(&self, message: &[u8], signature: &Signature) -> bool {
        imp::is_signed(self, message, signature)
    }
}

/// None if it is too much for the system to take at once.
pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    imp::sha256(data)
}

/// Without line breaks, and with the `=` at the end if it takes one.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    let data = match text {
        [data @ .., b'=', b'='] | [data @ .., b'='] => data,
        data => data,
    };
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for part in data.chunks(4) {
        let mut bits = 0u32;
        for &c in part {
            let value = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(value);
        }
        // Six bits a character, and eight a byte: what is left over has to be 0.
        let bytes = part.len() * 6 / 8;
        let spare = part.len() * 6 - bytes * 8;
        if bits & ((1 << spare) - 1) != 0 {
            return None;
        }
        let bits = (bits >> spare).to_be_bytes();
        out.extend(&bits[4 - bytes..]);
    }
    Some(out)
}

/// Updates are not for Linux, so nothing is ever signed there. Their tests run there too.
#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn is_signed(_: &super::PublicKey, _: &[u8], _: &super::Signature) -> bool {
        false
    }

    #[cfg(not(test))]
    pub fn sha256(_: &[u8]) -> Option<[u8; 32]> {
        None
    }

    #[cfg(test)]
    pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut sum = Command::new("sha256sum");
        let mut sum = sum.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
        sum.stdin.take()?.write_all(data).ok()?;
        let output = sum.wait_with_output().ok()?.stdout;
        let output = str::from_utf8(output.get(..64)?).ok()?;
        let bytes = (0..32).map(|i| u8::from_str_radix(&output[2 * i..2 * i + 2], 16).ok());
        bytes.collect::<Option<Vec<u8>>>()?.try_into().ok()
    }
}

#[cfg(windows)]
mod imp {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_PAD_PKCS1, BCRYPT_PKCS1_PADDING_INFO, BCRYPT_RSA_ALG_HANDLE, BCRYPT_RSAPUBLIC_BLOB,
        BCRYPT_SHA256_ALG_HANDLE, BCRYPT_SHA256_ALGORITHM, BCryptDestroyKey, BCryptHash,
        BCryptImportKeyPair, BCryptVerifySignature,
    };

    use super::{PublicKey, Signature};

    pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
        let len = data.len().try_into().ok()?;
        let mut hash = [0; 32];
        let (algorithm, out) = (BCRYPT_SHA256_ALG_HANDLE, hash.as_mut_ptr());
        let status = unsafe { BCryptHash(algorithm, null(), 0, data.as_ptr(), len, out, 32) };
        (status == 0).then_some(hash)
    }

    pub fn is_signed(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
        let Some(hash) = sha256(message) else { return false };
        let blob = key.blob();
        let mut key = null_mut();
        let status = unsafe {
            BCryptImportKeyPair(
                BCRYPT_RSA_ALG_HANDLE,
                null_mut(),
                BCRYPT_RSAPUBLIC_BLOB,
                &mut key,
                blob.as_ptr(),
                blob.len() as u32,
                0,
            )
        };
        if status != 0 {
            return false;
        }
        let padding = BCRYPT_PKCS1_PADDING_INFO { pszAlgId: BCRYPT_SHA256_ALGORITHM };
        let status = unsafe {
            BCryptVerifySignature(
                key,
                (&raw const padding).cast(),
                hash.as_ptr(),
                hash.len() as u32,
                signature.as_ptr(),
                signature.len() as u32,
                BCRYPT_PAD_PKCS1,
            )
        };
        unsafe { BCryptDestroyKey(key) };
        status == 0
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_long, c_uint, c_void};
    use std::ptr::{null, null_mut};

    use super::{PublicKey, Signature};

    pub type Ref = *const c_void;

    unsafe extern "C" {
        fn CC_SHA256(data: Ref, len: c_uint, hash: *mut u8) -> *mut u8;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDataCreate(allocator: Ref, bytes: *const u8, len: c_long) -> Ref;
        fn CFDictionaryCreate(
            allocator: Ref,
            keys: *const Ref,
            values: *const Ref,
            len: c_long,
            key_callbacks: Ref,
            value_callbacks: Ref,
        ) -> Ref;
        fn CFRelease(object: Ref);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecAttrKeyType: Ref;
        static kSecAttrKeyTypeRSA: Ref;
        static kSecAttrKeyClass: Ref;
        static kSecAttrKeyClassPublic: Ref;
        static kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256: Ref;
        fn SecKeyCreateWithData(data: Ref, attributes: Ref, error: *mut Ref) -> Ref;
        fn SecKeyVerifySignature(
            key: Ref,
            algorithm: Ref,
            message: Ref,
            signature: Ref,
            error: *mut Ref,
        ) -> u8;
    }

    /// An object that is ours to release.
    pub struct Owned(Ref);

    impl Owned {
        pub fn new(object: Ref) -> Option<Self> {
            (!object.is_null()).then_some(Self(object))
        }

        pub fn get(&self) -> Ref {
            self.0
        }

        fn data(bytes: &[u8]) -> Option<Self> {
            Self::new(unsafe { CFDataCreate(null(), bytes.as_ptr(), bytes.len() as c_long) })
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
        let len = data.len().try_into().ok()?;
        let mut hash = [0; 32];
        unsafe { CC_SHA256(data.as_ptr().cast(), len, hash.as_mut_ptr()) };
        Some(hash)
    }

    pub fn is_signed(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
        // SecKeyVerifySignature makes the SHA-256 of the message itself.
        let ask = || unsafe {
            let names = [kSecAttrKeyType, kSecAttrKeyClass];
            let values = [kSecAttrKeyTypeRSA, kSecAttrKeyClassPublic];
            let attributes = Owned::new(CFDictionaryCreate(
                null(),
                names.as_ptr(),
                values.as_ptr(),
                names.len() as c_long,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            ))?;
            let data = Owned::data(&key.pkcs1())?;
            let key = Owned::new(SecKeyCreateWithData(data.0, attributes.0, null_mut()))?;
            let (message, signature) = (Owned::data(message)?, Owned::data(signature)?);
            let algorithm = kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256;
            Some(SecKeyVerifySignature(key.0, algorithm, message.0, signature.0, null_mut()) == 1)
        };
        ask().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = include_str!("../tests/update/test-key-1.pub.pem");

    #[test]
    fn base64_is_strict() {
        assert_eq!(base64("").unwrap(), b"");
        assert_eq!(base64("Zg==").unwrap(), b"f");
        assert_eq!(base64("Zm8=").unwrap(), b"fo");
        assert_eq!(base64("Zm9v").unwrap(), b"foo");
        assert_eq!(base64("Zm9v+/8=").unwrap(), b"foo\xfb\xff");
        for wrong in [
            "Zg", "Zg=", "Z===", "=", "====", "Zm9v=", "Zh==", "Zm9=", "Zm 9", "Zm9v\n", "Zg==Zg==",
        ] {
            assert_eq!(base64(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn only_rsa_keys_of_the_right_size_are_taken() {
        let key = PublicKey::from_pem(KEY).unwrap();
        // The lengths that the numbers in front of them say.
        assert_eq!(key.pkcs1().len(), 4 + 0x18a);
        assert_eq!(key.blob().len(), 24 + 3 + SIZE);
        assert_eq!(&key.blob()[..12], b"RSA1\x00\x0c\x00\x00\x03\x00\x00\x00");
        // git on Windows may have changed the line endings.
        let plain = KEY.replace("\r\n", "\n");
        assert!(PublicKey::from_pem(&plain).is_some());
        assert!(PublicKey::from_pem(&plain.replace('\n', "\r\n")).is_some());

        let body = KEY.lines().nth(1).unwrap();
        for wrong in [
            String::new(),
            KEY.replace("PUBLIC", "RSA PUBLIC"),
            KEY.replace("-----END PUBLIC KEY-----", ""),
            KEY.replace(body, ""),
            // Another algorithm, and another exponent.
            KEY.replacen("BgkqhkiG9w0BAQEF", "BgkqhkiG9w0BAQoF", 1),
            KEY.replace("AgMBAAE=", "AgMBAAM="),
        ] {
            assert!(PublicKey::from_pem(&wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn sha256_is_the_one_of_the_standard() {
        let hex = |data: &[u8]| -> String {
            sha256(data).unwrap().iter().map(|b| format!("{b:02x}")).collect()
        };
        // From FIPS 180-4 and its examples.
        assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        );
    }
}
