use super::*;
use jni::{
    JNIEnv,
    objects::{JObject, JString},
    sys::{jlong, jstring},
};

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_updates(
    mut env: JNIEnv,
    _: JObject,
    request: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let input = String::from(env.get_string(&request).ok()?);
        Some(env.new_string(updates::run(&input)).ok()?.into_raw())
    }))
    .ok()
    .flatten()
    .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_buildKind(env: JNIEnv, _: JObject) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        env.new_string(BUILD.to_str().unwrap_or_default())
            .map(|s| s.into_raw())
            .unwrap_or_default()
    }))
    .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_open(
    env: JNIEnv,
    _: JObject,
    directory: JString,
    secret: JString,
) -> jlong {
    open_directory(env, directory, secret, Mailboxes::All)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_openConnected(
    env: JNIEnv,
    _: JObject,
    directory: JString,
    secret: JString,
) -> jlong {
    open_directory(env, directory, secret, Mailboxes::Connected)
}

fn open_directory(
    mut env: JNIEnv,
    directory: JString,
    secret: JString,
    mailboxes: Mailboxes,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let path: String = env.get_string(&directory).ok()?.into();
        let key = Zeroizing::new(String::from(env.get_string(&secret).ok()?));
        open(&path, &key, mailboxes).map(|h| h as jlong)
    }))
    .ok()
    .flatten()
    .unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_call(
    mut env: JNIEnv,
    _: JObject,
    handle: jlong,
    id: jlong,
    json: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let output = Zeroizing::new(boundary(|| {
            let input = Zeroizing::new(String::from(
                env.get_string(&json).map_err(|_| Error::Invalid)?,
            ));
            call(handle as u64, id as u64, &input)
        }));
        env.new_string(output.as_str())
            .map(|s| s.into_raw())
            .unwrap_or_default()
    }))
    .unwrap_or_default()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_cancel(
    _: JNIEnv,
    _: JObject,
    handle: jlong,
    id: jlong,
) {
    spoke_cancel(handle as u64, id as u64);
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_spoke_mail_Native_close(_: JNIEnv, _: JObject, handle: jlong) {
    spoke_close(handle as u64);
}
