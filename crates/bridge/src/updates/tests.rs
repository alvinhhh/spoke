use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::io;
use tempfile::tempdir;

fn asset(name: &str, contents: &[u8]) -> Value {
    json!({"name":name,"state":"uploaded","size":contents.len(),
           "digest":format!("sha256:{:x}", Sha256::digest(contents))})
}
fn release(name: &str) -> Value {
    json!({"tag_name":format!("v{name}"),"draft":false,"prerelease":false,
        "published_at":"2027-01-01T00:00:00Z","assets":[
            asset("Spoke-Setup.exe", b"test"),
            asset("Spoke-win-x64.zip", b"zip"),
            asset("Spoke-mac-arm64.zip", b"mac"),
            asset("Spoke-mac.xml", b"xml"),
            asset(&format!("Spoke-{name}-android-arm64.apk"), b"apk")]})
}
fn signed(manifest: &Value) -> (Vec<u8>, Vec<u8>) {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[98; 32]).unwrap();
    let payload = manifest.to_string();
    let signature = STANDARD.encode(pair.sign(payload.as_bytes()));
    let bytes = json!({"payload":payload, "signature":signature})
        .to_string()
        .into_bytes();
    (pair.public_key().as_ref().to_vec(), bytes)
}

fn fixture() -> Value {
    json!({"format":"org.spoke.mail.updates.v1","version":"1.0.10","changes":["Inbox opens faster."],
        "packages":[{"name":"Spoke-Setup.exe","size":4,"sha256":format!("{:x}",Sha256::digest(b"test"))}]})
}

#[test]
fn release_notes_are_local_and_dated() {
    let response: Value = serde_json::from_str(&run(r#"{"action":"history"}"#)).unwrap();
    let items = response["releases"].as_array().unwrap();
    assert!(!items.is_empty());
    assert_eq!(items.last().unwrap()["version"], "1.0.2");
    let mut newer = [u16::MAX; 3];
    for item in items {
        let number = version(item["version"].as_str().unwrap()).unwrap();
        assert!(number < newer);
        assert_eq!(item["date"].as_str().unwrap().len(), 10);
        assert!(!item["changes"].as_array().unwrap().is_empty());
        newer = number;
    }
    assert_eq!(STANDARD.decode(PUBLIC_KEY.trim()).unwrap().len(), 32);
    for invalid in [
        "{}",
        "garbage",
        r#"{"action":"check","installed":"1.0.2b","platform":"android"}"#,
        r#"{"action":"check","installed":"1.0.1","platform":"windows","url":"https://example.org"}"#,
    ] {
        assert!(run(invalid).contains("invalid"));
    }
}

#[test]
fn highest_stable_version_for_each_platform_wins() {
    let mut draft = release("3.0.0");
    draft["draft"] = json!(true);
    let mut preview = release("4.0.0");
    preview["prerelease"] = json!(true);
    let mut preparing = release("5.0.0");
    preparing["published_at"] = Value::Null;
    let mut only_android = release("1.0.11");
    only_android["assets"] = json!([asset("Spoke-1.0.11-android-arm64.apk", b"apk")]);
    let list: Vec<Release> = serde_json::from_value(json!([
        draft,
        release("1.0.10"),
        preview,
        preparing,
        only_android,
        release("1.0.9"),
        release("2.0.0-preview"),
        release("2.1.0+build"),
        release("2.0.3/dir"),
        release("01.1.0")
    ]))
    .unwrap();
    for platform in [Platform::Portable, Platform::Windows] {
        assert_eq!(newest(&list, platform, "1.0.9"), Ok(Some(1)));
        assert_eq!(newest(&list, platform, "1.0.10"), Ok(None));
    }
    assert_eq!(newest(&list, Platform::Android, "1.0.10"), Ok(Some(4)));
    assert_eq!(newest(&list, Platform::Android, "2.0.0"), Ok(None));
    for bad in [
        "1.0",
        "1.0.0.1",
        "1.0.65536",
        "+1.0.1",
        "1.00.1",
        "",
        " 1.0.0",
    ] {
        assert_eq!(version(bad), None);
    }
}

#[test]
fn signed_release_is_bound_to_tag_platform_and_asset() {
    let mut r: Release = serde_json::from_value(release("1.0.10")).unwrap();
    let (key, bytes) = signed(&fixture());
    assert_eq!(
        r.verify(Platform::Windows, &bytes, &key).unwrap().0.name,
        "Spoke-Setup.exe"
    );
    assert!(r.verify(Platform::Portable, &bytes, &key).is_err());
    assert!(r.verify(Platform::Windows, &bytes, &[0; 32]).is_err());
    assert!(
        r.verify(
            Platform::Windows,
            &bytes,
            &STANDARD.decode(PUBLIC_KEY.trim()).unwrap()
        )
        .is_err()
    );
    let altered = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("Inbox", "Mailbox");
    assert!(
        r.verify(Platform::Windows, altered.as_bytes(), &key)
            .is_err()
    );
    r.tag_name = "v1.0.11".into();
    assert!(r.verify(Platform::Windows, &bytes, &key).is_err());
    r.tag_name = "v1.0.10".into();
    r.assets[0].digest = Some("sha256:abc".into());
    assert!(r.verify(Platform::Windows, &bytes, &key).is_err());
    r.assets[0].digest = None;
    r.assets[0].size += 1;
    assert!(r.verify(Platform::Windows, &bytes, &key).is_err());
    r.assets[0].size -= 1;
    r.assets[0].state = "open".into();
    assert!(r.verify(Platform::Windows, &bytes, &key).is_err());
    r.assets[0].state = "uploaded".into();
    let mut repeated = fixture();
    let copy = repeated["packages"][0].clone();
    repeated["packages"].as_array_mut().unwrap().push(copy);
    assert!(
        r.verify(Platform::Windows, &signed(&repeated).1, &key)
            .is_err()
    );
    r.assets
        .push(serde_json::from_value(asset("Spoke-Setup.exe", b"test")).unwrap());
    assert!(r.verify(Platform::Windows, &bytes, &key).is_err());
}

#[test]
fn redirects_stay_on_github() {
    for url in [
        "http://github.com/a",
        "https://github.com.example.org/f",
        "https://evil@github.com/a",
        "https://github.com:5000/",
        "https://127.0.0.1/",
        "https://spoke.alvinhua.ng/",
    ] {
        assert!(!allowed(&Url::parse(url).unwrap()));
    }
    assert!(allowed(
        &Url::parse("https://release-assets.githubusercontent.com/f").unwrap()
    ));
}

#[test]
fn interrupted_or_altered_files_never_replace_existing_data() {
    struct Interrupted;
    impl Read for Interrupted {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }
    let root = tempdir().unwrap();
    let folder = root.path().join("updates");
    fs::create_dir(&folder).unwrap();
    let outbox = root.path().join("pending");
    fs::write(&outbox, "scheduled").unwrap();
    let package: Package = serde_json::from_value(fixture()["packages"][0].clone()).unwrap();
    let target = folder.join(&package.name);
    assert_eq!(
        stage(&folder, &package, Interrupted),
        Err(Error::Connection)
    );
    for content in ["", "tes", "test!", "fake"] {
        assert_eq!(
            stage(&folder, &package, content.as_bytes()),
            Err(Error::Verification)
        );
        assert!(!target.exists());
        assert!(!folder.join("download.part").exists());
    }
    fs::write(&target, "old").unwrap();
    assert_eq!(
        stage(&folder, &package, "test".as_bytes()),
        Err(Error::Storage)
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "old");
    fs::remove_file(&target).unwrap();
    stage(&folder, &package, "test".as_bytes()).unwrap();
    assert_eq!(fs::read_to_string(target).unwrap(), "test");
    assert_eq!(fs::read_to_string(outbox).unwrap(), "scheduled");
}

#[test]
fn changed_offers_are_never_installed_under_the_previous_consent() {
    let (key, metadata) = signed(&fixture());
    let contents = b"test";
    let root = tempdir().unwrap();
    let mut record = release("1.0.10");
    record["assets"]
        .as_array_mut()
        .unwrap()
        .push(asset(INDEX, &metadata));
    let index = json!([record]).to_string();
    let fetch = |url: &str, _| {
        Ok(io::Cursor::new(if url == LIST {
            index.as_bytes()
        } else if url == format!("{DOWNLOAD}/v1.0.10/{INDEX}") {
            metadata.as_slice()
        } else {
            panic!("unexpected package download: {url}");
        }))
    };
    let installed = "1.0.9";
    let ready = resolve(
        Request::Check {
            installed: installed.into(),
            platform: Platform::Windows,
        },
        &key,
        fetch,
    )
    .unwrap();
    assert_eq!(ready["version"], "1.0.10");
    let digest = ready["package"]["sha256"].as_str().unwrap();
    let download = |version: &str, sha256: &str| Request::Download {
        installed: installed.into(),
        platform: Platform::Windows,
        version: version.into(),
        sha256: sha256.into(),
        directory: root.path().to_str().unwrap().into(),
    };
    for request in [
        download("1.0.8", digest),
        download("1.0.10", &"0".repeat(64)),
    ] {
        assert_eq!(resolve(request, &key, fetch), Err(Error::Changed));
    }
    assert_eq!(
        resolve(download("1.0.10", digest), &key, |_, _| Ok(&b"[]"[..])),
        Err(Error::Changed)
    );
    assert_eq!(root.path().read_dir().unwrap().count(), 0);
    let result = resolve(download("1.0.10", digest), &key, |url, seconds| {
        if url == format!("{DOWNLOAD}/v1.0.10/Spoke-Setup.exe") {
            Ok(io::Cursor::new(contents.as_slice()))
        } else {
            fetch(url, seconds)
        }
    })
    .unwrap();
    assert_eq!(result, json!({"status":"ready","name":"Spoke-Setup.exe"}));
    assert_eq!(
        fs::read(root.path().join("Spoke-Setup.exe")).unwrap(),
        contents
    );
}

#[test]
fn oversize_or_uncertified_metadata_cannot_offer_an_update() {
    assert_eq!(bytes(&b"abc"[..], 2), Err(Error::Verification));
    let list = json!([release("1.0.10")]).to_string();
    for platform in [Platform::Portable, Platform::Android, Platform::Windows] {
        let request = Request::Check {
            installed: "1.0.2".into(),
            platform,
        };
        assert_eq!(
            resolve(request, &[], |url, _| {
                assert_eq!(url, LIST);
                Ok(list.as_bytes())
            }),
            Err(Error::Verification)
        );
    }
}

#[test]
fn signed_publisher_output_stages_only_the_requested_package() {
    // scripts/release_updates.py and Sparkle's sign_update produced this test manifest.
    let metadata = include_bytes!("test-release.json");
    let pair = Ed25519KeyPair::from_seed_unchecked(&[98; 32]).unwrap();
    let key = pair.public_key().as_ref();
    let mut record = release("1.0.10");
    record["assets"]
        .as_array_mut()
        .unwrap()
        .push(asset(INDEX, metadata));
    let list = json!([record]).to_string();
    for (platform, content) in [
        (Platform::Portable, &b"zip"[..]),
        (Platform::Windows, &b"test"[..]),
        (Platform::Android, &b"apk"[..]),
    ] {
        let root = tempdir().unwrap();
        let installed = "1.0.2".to_owned();
        let name = platform.package("1.0.10");
        let fetch = |url: &str, _| {
            if url == LIST {
                Ok(list.as_bytes())
            } else if url == format!("{DOWNLOAD}/v1.0.10/{INDEX}") {
                Ok(&metadata[..])
            } else {
                assert_eq!(url, format!("{DOWNLOAD}/v1.0.10/{name}"));
                Ok(content)
            }
        };
        let check = resolve(
            Request::Check {
                platform,
                installed: installed.clone(),
            },
            key,
            fetch,
        )
        .unwrap();
        assert_eq!(check["status"], "available");
        assert_eq!(check["changes"][1], "What’s new works offline.");
        assert_eq!(check["package"]["name"], name);
        let update = Request::Download {
            platform,
            installed,
            directory: root.path().to_str().unwrap().into(),
            version: check["version"].as_str().unwrap().into(),
            sha256: check["package"]["sha256"].as_str().unwrap().into(),
        };
        let reply = resolve(update, key, fetch).unwrap();
        assert_eq!(reply, json!({"status":"ready","name":name}));
        assert_eq!(fs::read(root.path().join(name)).unwrap(), content);
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
    }
}
