use jni::objects::{JByteArray, JClass, JString, JValue};
use jni::strings::JNIString;
use jni::sys::{jboolean, jint, jlong};
use jni::{Env, NativeMethod, bind_java_type, jni_sig, jni_str, native_method};
use vpn_infrastructure::release_feed::{
    BuildIdentity, MAX_LISTING_BYTES, MAX_MANIFEST_BYTES, Platform, ReleaseChannel,
    ReleaseIdentity, ReleaseListing, ReleaseVersion, VerifiedRelease,
};

bind_java_type! {
    UpdateBuild => "com.kobaproduction.blazer.UpdateChannel",
    methods {
        fn name() -> JString,
        fn version() -> JString,
        fn commit() -> JString,
        fn sequence() -> jint,
    },
}

bind_java_type! { JavaRelease => "com.kobaproduction.blazer.ReleaseNative$Verified" }

const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.ReleaseNative",
    static extern fn manifest_url(listing: [jbyte], nightly: jboolean) -> JString,
};

const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.ReleaseNative",
    type_map = { JavaRelease => "com.kobaproduction.blazer.ReleaseNative$Verified" },
    static extern fn verify_release(listing: [jbyte], manifest: [jbyte], nightly: jboolean) -> JavaRelease,
};

const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.ReleaseNative",
    type_map = { UpdateBuild => "com.kobaproduction.blazer.UpdateChannel" },
    static extern fn is_newer(candidate: UpdateBuild, installed: UpdateBuild) -> jboolean,
};

fn channel(nightly: jboolean) -> ReleaseChannel {
    if nightly {
        ReleaseChannel::Nightly
    } else {
        ReleaseChannel::Stable
    }
}

fn bounded_bytes(
    env: &mut Env<'_>,
    bytes: &JByteArray<'_>,
    limit: u64,
) -> jni::errors::Result<Vec<u8>> {
    if bytes.len(env)? as u64 > limit {
        env.throw_new(
            jni_str!("java/io/IOException"),
            jni_str!("UpdateFeed: response exceeds the size limit"),
        )?;
        return Err(jni::errors::Error::JavaException);
    }
    env.convert_byte_array(bytes)
}

fn checked<T>(env: &mut Env<'_>, result: Result<T, String>) -> jni::errors::Result<T> {
    result.or_else(|message| {
        let message = JNIString::from(message);
        env.throw_new(jni_str!("java/io/IOException"), &message)?;
        Err(jni::errors::Error::JavaException)
    })
}

fn read_listing(
    env: &mut Env<'_>,
    listing: &JByteArray<'_>,
) -> jni::errors::Result<ReleaseListing> {
    let bytes = bounded_bytes(env, listing, MAX_LISTING_BYTES)?;
    checked(env, ReleaseListing::parse(&bytes))
}

fn manifest_url<'local>(
    env: &mut Env<'local>,
    _: JClass<'local>,
    listing: JByteArray<'local>,
    nightly: jboolean,
) -> jni::errors::Result<JString<'local>> {
    let listing = read_listing(env, &listing)?;
    match checked(env, listing.manifest_url(channel(nightly)))? {
        Some(url) => env.new_string(url),
        None => Ok(JString::null()),
    }
}

fn verify_release<'local>(
    env: &mut Env<'local>,
    _: JClass<'local>,
    listing: JByteArray<'local>,
    manifest: JByteArray<'local>,
    nightly: jboolean,
) -> jni::errors::Result<JavaRelease<'local>> {
    let listing = read_listing(env, &listing)?;
    let bytes = bounded_bytes(env, &manifest, MAX_MANIFEST_BYTES)?;
    let release = checked(
        env,
        listing.verify(channel(nightly), &bytes, Platform::Android),
    )?;
    match release {
        Some(release) => java_release(env, release),
        None => Ok(JavaRelease::null()),
    }
}

fn java_release<'local>(
    env: &mut Env<'local>,
    release: VerifiedRelease,
) -> jni::errors::Result<JavaRelease<'local>> {
    let strings = release_strings(env, &release)?;
    let result = env.new_object(
        jni_str!("com/kobaproduction/blazer/ReleaseNative$Verified"),
        jni_sig!("(Ljava/lang/String;Ljava/lang/String;IILjava/lang/String;ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JLjava/lang/String;)V"),
&strings.arguments(&release),
    )?;
    JavaRelease::cast_local(env, result)
}

struct ReleaseStrings<'local> {
    version: JString<'local>,
    channel: JString<'local>,
    commit: JString<'local>,
    display: JString<'local>,
    url: JString<'local>,
    name: JString<'local>,
    download_url: JString<'local>,
    digest: JString<'local>,
}

impl<'local> ReleaseStrings<'local> {
    fn arguments(&self, release: &VerifiedRelease) -> [JValue<'_>; 12] {
        [
            JValue::Object(&self.version),
            JValue::Object(&self.channel),
            JValue::Int(release.identity.build.sequence as jint),
            JValue::Int(release.revision.unwrap_or_default() as jint),
            JValue::Object(&self.commit),
            JValue::Int(release.version_code.unwrap_or_default() as jint),
            JValue::Object(&self.display),
            JValue::Object(&self.url),
            JValue::Object(&self.name),
            JValue::Object(&self.download_url),
            JValue::Long(release.size as jlong),
            JValue::Object(&self.digest),
        ]
    }
}

fn release_strings<'local>(
    env: &mut Env<'local>,
    release: &VerifiedRelease,
) -> jni::errors::Result<ReleaseStrings<'local>> {
    let version = env.new_string(release.identity.version.to_string())?;
    let channel = env.new_string(release.identity.channel.name())?;
    let commit = env.new_string(&release.identity.build.commit)?;
    let display = env.new_string(&release.display)?;
    let url = env.new_string(&release.release_url)?;
    let name = env.new_string(&release.name)?;
    let download_url = env.new_string(&release.download_url)?;
    let digest = env.new_string(&release.sha256)?;
    Ok(ReleaseStrings {
        version,
        channel,
        commit,
        display,
        url,
        name,
        download_url,
        digest,
    })
}

fn is_newer<'local>(
    env: &mut Env<'local>,
    _: JClass<'local>,
    candidate: UpdateBuild<'local>,
    installed: UpdateBuild<'local>,
) -> jni::errors::Result<jboolean> {
    let Some(candidate) = build_identity(env, &candidate)? else {
        return Ok(false);
    };
    Ok(build_identity(env, &installed)?.is_some_and(|installed| {
        candidate.is_update_for(installed.version, installed.channel, Some(&installed.build))
    }))
}

fn build_identity(
    env: &mut Env<'_>,
    build: &UpdateBuild<'_>,
) -> jni::errors::Result<Option<ReleaseIdentity>> {
    let version = build.version(env)?.mutf8_chars(env)?.to_string();
    let channel = build.name(env)?.mutf8_chars(env)?.to_string();
    let commit = build.commit(env)?.mutf8_chars(env)?.to_string();
    let sequence = u32::try_from(build.sequence(env)?).unwrap_or_default();
    Ok(ReleaseVersion::parse(&version)
        .filter(|version| version.fits_android())
        .zip(ReleaseChannel::parse(&channel))
        .zip(BuildIdentity::parse(&commit, sequence))
        .map(|((version, channel), build)| ReleaseIdentity {
            version,
            channel,
            build,
        }))
}
