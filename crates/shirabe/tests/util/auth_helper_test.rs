//! ref: composer/tests/Composer/Test/Util/AuthHelperTest.php sha1:1f63518cc01edf2de99a746b0381e2ba2224061b

use crate::config_stub::ConfigStubBuilder;
use crate::io_mock::{Expectation, IOMock, IOMockGuard, get_io_mock};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::ConfigSourceInterface;
use shirabe::io::{IOInterface, io_interface};
use shirabe::util::{AuthHelper, Bitbucket, StoreAuth, StreamContextOptions};
use shirabe_php_shim::{
    Catch as _, PhpMixed, ToPhpString, base64_encode, bformat, error_message, json_encode, time,
};
use shirabe_symfony_console::input::InputValue;

// Mirrors AuthHelperTest::setUp: a DEBUG-verbosity IOMock plus a real Config, both
// shared with the AuthHelper under test. The IOMockGuard runs assert_complete on drop.
struct Fixture {
    io: std::rc::Rc<IOMock>,
    config: std::rc::Rc<shirabe::config::Config>,
    auth_helper: AuthHelper,
    _guard: IOMockGuard,
}

fn set_up_with_config(config: std::rc::Rc<shirabe::config::Config>) -> Fixture {
    let (mock, guard) = get_io_mock(io_interface::DEBUG).unwrap();
    let io: std::rc::Rc<dyn IOInterface> = mock.clone();
    let auth_helper = AuthHelper::new(io, config.clone());
    Fixture {
        io: mock,
        config,
        auth_helper,
        _guard: guard,
    }
}

fn set_up() -> Fixture {
    set_up_with_config(ConfigStubBuilder::new().build_shared())
}

// Mirrors AuthHelperTest::expectsAuthentication: pre-seed the IO so hasAuthentication
// and getAuthentication return the given credentials for `origin`.
fn expects_authentication(
    io: &std::rc::Rc<IOMock>,
    origin: &BStr,
    username: &BStr,
    password: &BStr,
) {
    io.set_authentication(
        BString::from(origin),
        BString::from(username),
        Some(BString::from(password)),
    );
}

fn header_strings(options: &IndexMap<BString, PhpMixed>) -> Vec<BString> {
    options
        .get(B("http"))
        .and_then(|v| v.as_array())
        .and_then(|http| http.get(B("header")))
        .and_then(|v| v.as_list())
        .map(|list| {
            list.iter()
                .map(|v| BString::from(v.as_string().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default()
}

fn base_headers() -> Vec<PhpMixed> {
    vec![
        PhpMixed::string(BString::from("Accept-Encoding: gzip")),
        PhpMixed::string(BString::from("Connection: close")),
    ]
}

fn http_options_with_headers() -> IndexMap<BString, PhpMixed> {
    let mut http = IndexMap::new();
    http.insert("header".into(), PhpMixed::List(base_headers()));
    let mut options = IndexMap::new();
    options.insert("http".into(), PhpMixed::Array(http));
    options
}

#[test]
fn test_add_authentication_header_without_auth_credentials() {
    let mut f = set_up();
    let options = http_options_with_headers();
    let origin = "http://example.org";
    let url = "file://example";

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec!["Accept-Encoding: gzip", "Connection: close"]
    );
}

#[test]
fn test_add_authentication_header_with_bearer_password() {
    let mut f = set_up();
    let options = http_options_with_headers();
    let origin = BStr::new("http://example.org");
    let url = "file://example";
    expects_authentication(&f.io, origin, BStr::new("my_username"), BStr::new("bearer"));
    f.io.expects(
        vec![Expectation::text("Using Bearer token authentication")],
        false,
    )
    .unwrap();

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec![
            "Accept-Encoding: gzip",
            "Connection: close",
            "Authorization: Bearer my_username",
        ]
    );
}

#[test]
fn test_add_authentication_header_with_github_token() {
    let mut f = set_up();
    f.io.expects(
        vec![Expectation::text("Using GitHub token authentication")],
        false,
    )
    .unwrap();
    let options = http_options_with_headers();
    let origin = BStr::new("github.com");
    let url = "https://api.github.com/";
    expects_authentication(
        &f.io,
        origin,
        BStr::new("my_username"),
        BStr::new("x-oauth-basic"),
    );

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec![
            "Accept-Encoding: gzip",
            "Connection: close",
            "Authorization: token my_username",
        ]
    );
}

#[test]
fn test_add_authentication_options_for_client_certificate() {
    let mut f = set_up();
    let options = IndexMap::new();
    let origin = BStr::new("example.org");
    let url = "file://example";

    let mut certificate_configuration = IndexMap::new();
    certificate_configuration.insert(
        "local_cert".into(),
        PhpMixed::string(BString::from("certificate value")),
    );
    certificate_configuration.insert(
        "local_pk".into(),
        PhpMixed::string(BString::from("key value")),
    );
    certificate_configuration.insert(
        "passphrase".into(),
        PhpMixed::string(BString::from("passphrase value")),
    );
    let password = json_encode(&PhpMixed::Array(certificate_configuration.clone())).unwrap();
    expects_authentication(
        &f.io,
        origin,
        BStr::new("client-certificate"),
        password.to_owned().as_bstr(),
    );

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        options.get(B("ssl")),
        Some(&PhpMixed::Array(certificate_configuration))
    );
}

/// ref: AuthHelperTest::gitlabAuthenticationProvider
fn gitlab_authentication_provider() -> Vec<(
    &'static BStr,
    &'static BStr,
    &'static BStr,
    &'static BStr,
    &'static BStr,
    &'static BStr,
)> {
    vec![
        (
            BStr::new("oauth token"),
            BStr::new("my_token"),
            BStr::new("oauth2"),
            BStr::new("Using GitLab OAuth token authentication"),
            BStr::new("Authorization: Bearer my_token"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=abc",
            ),
        ),
        (
            BStr::new("private token"),
            BStr::new("my_token"),
            BStr::new("private-token"),
            BStr::new("Using GitLab private token authentication"),
            BStr::new("PRIVATE-TOKEN: my_token"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=abc",
            ),
        ),
        // GitLab's Composer package registry only accepts job tokens via basic auth
        (
            BStr::new("CI job token, registry"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using HTTP basic authentication with username \"gitlab-ci-token\""),
            BStr::new("Authorization: Basic Z2l0bGFiLWNpLXRva2VuOm15X3Rva2Vu"),
            BStr::new("https://gitlab.com/api/v4/group/123/-/packages/composer/packages.json"),
        ),
        // GitLab::authorize_oauth swaps the slots, so both orderings must work
        (
            BStr::new("CI job token, slots swapped, registry"),
            BStr::new("my_token"),
            BStr::new("gitlab-ci-token"),
            BStr::new("Using HTTP basic authentication with username \"gitlab-ci-token\""),
            BStr::new("Authorization: Basic Z2l0bGFiLWNpLXRva2VuOm15X3Rva2Vu"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/123/packages/composer/archives/foo/bar.zip?sha=abc",
            ),
        ),
        (
            BStr::new("CI job token, registry on sub-path install"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using HTTP basic authentication with username \"gitlab-ci-token\""),
            BStr::new("Authorization: Basic Z2l0bGFiLWNpLXRva2VuOm15X3Rva2Vu"),
            BStr::new(
                "https://gitlab.com/gitlab/api/v4/group/123/-/packages/composer/p2/foo/bar.json",
            ),
        ),
        (
            BStr::new("CI job token, project registry root"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using HTTP basic authentication with username \"gitlab-ci-token\""),
            BStr::new("Authorization: Basic Z2l0bGFiLWNpLXRva2VuOm15X3Rva2Vu"),
            BStr::new("https://gitlab.com/api/v4/projects/123/packages/composer"),
        ),
        // everywhere else GitLab accepts job tokens via the JOB-TOKEN header
        (
            BStr::new("CI job token, repository API"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using GitLab CI job token authentication"),
            BStr::new("JOB-TOKEN: my_token"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=abc",
            ),
        ),
        (
            BStr::new("CI job token, slots swapped, repository API"),
            BStr::new("my_token"),
            BStr::new("gitlab-ci-token"),
            BStr::new("Using GitLab CI job token authentication"),
            BStr::new("JOB-TOKEN: my_token"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/files/composer%2Ejson/raw?ref=abc",
            ),
        ),
        (
            BStr::new("CI job token, repository API on sub-path install"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using GitLab CI job token authentication"),
            BStr::new("JOB-TOKEN: my_token"),
            BStr::new("https://gitlab.com/gitlab/api/v4/projects/123/repository/tags?per_page=100"),
        ),
        (
            BStr::new("CI job token, job artifacts"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using GitLab CI job token authentication"),
            BStr::new("JOB-TOKEN: my_token"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/123/jobs/artifacts/main/download?job=build",
            ),
        ),
        (
            BStr::new("CI job token, registry-like query string"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using GitLab CI job token authentication"),
            BStr::new("JOB-TOKEN: my_token"),
            BStr::new(
                "https://gitlab.com/api/v4/projects/123/repository/files/foo/raw?ref=/api/v4/projects/x/packages/composer/",
            ),
        ),
        (
            BStr::new("CI job token, project root"),
            BStr::new("gitlab-ci-token"),
            BStr::new("my_token"),
            BStr::new("Using GitLab CI job token authentication"),
            BStr::new("JOB-TOKEN: my_token"),
            BStr::new("https://gitlab.com/api/v4/projects/foo%2Fbar"),
        ),
    ]
}

fn add_authentication_header_with_gitlab_token(
    username: &BStr,
    password: &BStr,
    expected_message: &BStr,
    expected_header: &BStr,
    url: &BStr,
) {
    let config = ConfigStubBuilder::new()
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .build_shared();
    let mut f = set_up_with_config(config);
    f.io.expects(vec![Expectation::text(expected_message)], false)
        .unwrap();
    let options = http_options_with_headers();
    let origin = BStr::new("gitlab.com");
    expects_authentication(&f.io, origin, username, password);

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec![
            BStr::new("Accept-Encoding: gzip"),
            BStr::new("Connection: close"),
            expected_header,
        ]
    );
}

#[test]
fn test_add_authentication_header_with_gitlab_token() {
    for (label, username, password, expected_message, expected_header, url) in
        gitlab_authentication_provider()
    {
        eprintln!("case: {}", label.display_lossy());
        add_authentication_header_with_gitlab_token(
            username,
            password,
            expected_message,
            expected_header,
            url,
        );
    }
}

#[test]
fn test_add_authentication_header_with_bitbucket_oath_token() {
    let mut f = set_up();
    f.io.expects(
        vec![Expectation::text(
            "Using Bitbucket OAuth token authentication",
        )],
        false,
    )
    .unwrap();
    let options = http_options_with_headers();
    let origin = BStr::new("bitbucket.org");
    let url = "https://bitbucket.org/site/oauth2/authorize";
    expects_authentication(
        &f.io,
        origin,
        BStr::new("x-token-auth"),
        BStr::new("my_password"),
    );

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec![
            "Accept-Encoding: gzip",
            "Connection: close",
            "Authorization: Bearer my_password",
        ]
    );
}

fn add_authentication_header_with_bitbucket_public_url(url: &BStr) {
    let mut f = set_up();
    let options = http_options_with_headers();
    let origin = BStr::new("bitbucket.org");
    expects_authentication(
        &f.io,
        origin,
        BStr::new("x-token-auth"),
        BStr::new("my_password"),
    );

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec!["Accept-Encoding: gzip", "Connection: close"]
    );
}

#[test]
fn test_add_authentication_header_with_bitbucket_public_url() {
    add_authentication_header_with_bitbucket_public_url(BStr::new(
        "https://bitbucket.org/user/repo/downloads/whatever",
    ));
    add_authentication_header_with_bitbucket_public_url(BStr::new(
        "https://bbuseruploads.s3.amazonaws.com/9421ee72-638e-43a9-82ea-39cfaae2bfaa/downloads/b87c59d9-54f3-4922-b711-d89059ec3bcf",
    ));
}

fn add_authentication_header_with_basic_http_authentication(
    url: &BStr,
    origin: &BStr,
    username: &BStr,
    password: &BStr,
) {
    let mut f = set_up();
    f.io.expects(
        vec![Expectation::text(bformat!(
            "Using HTTP basic authentication with username \"{username}\""
        ))],
        false,
    )
    .unwrap();
    let options = http_options_with_headers();
    expects_authentication(&f.io, origin, username, password);

    let expected = bformat!(
        "Authorization: Basic {}",
        base64_encode(bformat!("{username}:{password}"))
    );

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            BStr::new(origin),
            BStr::new(url),
        )
        .unwrap()
        .into_array();

    assert_eq!(
        header_strings(&options),
        vec![
            BString::from("Accept-Encoding: gzip"),
            BString::from("Connection: close"),
            expected,
        ]
    );
}

#[test]
fn test_add_authentication_header_with_basic_http_authentication() {
    add_authentication_header_with_basic_http_authentication(
        Bitbucket::OAUTH2_ACCESS_TOKEN_URL,
        BStr::new("bitbucket.org"),
        BStr::new("x-token-auth"),
        BStr::new("my_password"),
    );
    add_authentication_header_with_basic_http_authentication(
        BStr::new("https://some-api.url.com"),
        BStr::new("some-api.url.com"),
        BStr::new("my_username"),
        BStr::new("my_password"),
    );
    add_authentication_header_with_basic_http_authentication(
        BStr::new("https://gitlab.com"),
        BStr::new("gitlab.com"),
        BStr::new("my_username"),
        BStr::new("my_password"),
    );
}

#[test]
fn test_add_authentication_header_with_basic_http_authentication_masks_token_username() {
    let mut f = set_up();
    let origin = BStr::new("some-api.url.com");
    let username = BStr::new("ghp_1234567890abcdefghijklmnopqrstuvwxyzAB");
    let password = BStr::new("x-oauth-basic");

    let mut http: IndexMap<BString, PhpMixed> = IndexMap::new();
    http.insert("header".into(), PhpMixed::List(vec![]));
    let mut options: IndexMap<BString, PhpMixed> = IndexMap::new();
    options.insert("http".into(), PhpMixed::Array(http));

    expects_authentication(&f.io, origin, username, password);

    // the displayed username must be obfuscated so a token in the user slot does not leak to verbose logs
    // (only the first 3 chars are kept, enough to tell which kind of token is in use)
    f.io.expects(
        vec![Expectation::text(
            "Using HTTP basic authentication with username \"ghp***\"",
        )],
        true,
    )
    .unwrap();

    let options = f
        .auth_helper
        .add_authentication_options(
            options.try_into().unwrap(),
            origin,
            BStr::new("https://some-api.url.com"),
        )
        .unwrap()
        .into_array();

    // the actual auth header must still contain the real, un-obfuscated credentials
    assert_eq!(
        vec![bformat!(
            "Authorization: Basic {}",
            base64_encode(bformat!("{username}:{password}"))
        )],
        header_strings(&options)
    );
}

#[test]
fn test_is_public_bit_bucket_download_with_bitbucket_public_url() {
    let f = set_up();
    assert!(f.auth_helper.is_public_bit_bucket_download(BStr::new(
        "https://bitbucket.org/user/repo/downloads/whatever"
    )));
    assert!(f.auth_helper.is_public_bit_bucket_download(
        BStr::new("https://bbuseruploads.s3.amazonaws.com/9421ee72-638e-43a9-82ea-39cfaae2bfaa/downloads/b87c59d9-54f3-4922-b711-d89059ec3bcf"),
    ));
}

#[test]
fn test_is_public_bit_bucket_download_with_non_bitbucket_public_url() {
    let f = set_up();
    assert!(
        !f.auth_helper.is_public_bit_bucket_download(BStr::new(
            "https://bitbucket.org/site/oauth2/authorize"
        ))
    );
}

// Mirrors the PHPUnit mock of ConfigSourceInterface used by the storeAuth tests.
// Methods left without an expectation panic if called.
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_config_source {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub ConfigSource {}
        impl ConfigSourceInterface for ConfigSource {
            fn add_repository(&self, name: &bstr::BStr, config: PhpMixed, append: bool) -> anyhow::Result<()>;
            fn insert_repository(&self, name: &bstr::BStr, config: PhpMixed, reference_name: &bstr::BStr, offset: i64) -> anyhow::Result<()>;
            fn set_repository_url(&self, name: &bstr::BStr, url: &bstr::BStr) -> anyhow::Result<()>;
            fn remove_repository(&self, name: &bstr::BStr) -> anyhow::Result<()>;
            fn add_config_setting(&self, name: &bstr::BStr, value: PhpMixed) -> anyhow::Result<()>;
            fn remove_config_setting(&self, name: &bstr::BStr) -> anyhow::Result<()>;
            fn add_property(&self, name: &bstr::BStr, value: PhpMixed) -> anyhow::Result<()>;
            fn remove_property(&self, name: &bstr::BStr) -> anyhow::Result<()>;
            fn add_link(&self, r#type: &bstr::BStr, name: &bstr::BStr, value: &bstr::BStr) -> anyhow::Result<()>;
            fn remove_link(&self, r#type: &bstr::BStr, name: &bstr::BStr) -> anyhow::Result<()>;
            fn get_name(&self) -> anyhow::Result<bstr::BString>;
        }
    }
}
use mock_config_source::MockConfigSource;

fn expected_auth_setting(username: &BStr, password: &BStr) -> PhpMixed {
    let mut auth = IndexMap::new();
    auth.insert(
        "username".into(),
        PhpMixed::string(username.to_php_string()),
    );
    auth.insert(
        "password".into(),
        PhpMixed::string(password.to_php_string()),
    );
    PhpMixed::Array(auth)
}

#[test]
fn test_store_auth_automatically() {
    let f = set_up();
    let origin = BStr::new("github.com");
    expects_authentication(
        &f.io,
        origin,
        BStr::new("my_username"),
        BStr::new("my_password"),
    );

    let mut source = MockConfigSource::new();
    source
        .expect_get_name()
        .returning(|| Ok("https://api.gitlab.com/source".into()));
    let expected = expected_auth_setting(BStr::new("my_username"), BStr::new("my_password"));
    source
        .expect_add_config_setting()
        .times(1)
        .withf(move |name, value| name == "http-basic.github.com" && *value == expected)
        .returning(|_, _| Ok(()));
    f.config.set_auth_config_source(std::rc::Rc::new(source));

    f.auth_helper
        .store_auth(BStr::new(origin), StoreAuth::Bool(true))
        .unwrap();
}

#[test]
fn test_store_auth_with_prompt_yes_answer() {
    let f = set_up();
    let origin = BStr::new("github.com");
    expects_authentication(
        &f.io,
        origin,
        BStr::new("my_username"),
        BStr::new("my_password"),
    );
    let config_source_name = "https://api.gitlab.com/source";

    f.io.expects(
        vec![Expectation::ask(
            bformat!(
                "Do you want to store credentials for {origin} in {config_source_name} ? [Yn] "
            ),
            "y",
        )],
        false,
    )
    .unwrap();

    let mut source = MockConfigSource::new();
    source
        .expect_get_name()
        .times(1)
        .returning(move || Ok(config_source_name.into()));
    let expected = expected_auth_setting(BStr::new("my_username"), BStr::new("my_password"));
    source
        .expect_add_config_setting()
        .times(1)
        .withf(move |name, value| name == "http-basic.github.com" && *value == expected)
        .returning(|_, _| Ok(()));
    f.config.set_auth_config_source(std::rc::Rc::new(source));

    f.auth_helper
        .store_auth(BStr::new(origin), StoreAuth::Prompt)
        .unwrap();
}

#[test]
fn test_store_auth_with_prompt_no_answer() {
    let f = set_up();
    let origin = "github.com";
    let config_source_name = "https://api.gitlab.com/source";

    f.io.expects(
        vec![Expectation::ask(
            bformat!(
                "Do you want to store credentials for {origin} in {config_source_name} ? [Yn] "
            ),
            "n",
        )],
        false,
    )
    .unwrap();

    let mut source = MockConfigSource::new();
    source
        .expect_get_name()
        .times(1)
        .returning(move || Ok(config_source_name.into()));
    source.expect_add_config_setting().times(0);
    f.config.set_auth_config_source(std::rc::Rc::new(source));

    f.auth_helper
        .store_auth(BStr::new(origin), StoreAuth::Prompt)
        .unwrap();
}

// Mirrors AuthHelperTest::testStoreAuthWithPromptInvalidAnswer. The PHP test mocks
// `askAndValidate` itself to invoke the validator directly with an invalid answer, so the
// RuntimeException it raises propagates out of `storeAuth` without exercising any interactive
// retry loop; `IOStub::with_ask_and_validate_answer` mirrors that directly.
#[test]
fn test_store_auth_with_prompt_invalid_answer() {
    use crate::io_stub::IOStub;
    use shirabe_php_shim::RuntimeException;

    let origin = "github.com";
    let config_source_name = "https://api.gitlab.com/source";

    let io = std::rc::Rc::new(
        IOStub::new().with_ask_and_validate_answer(InputValue::String(BString::from("invalid"))),
    );
    let config = ConfigStubBuilder::new().build_shared();

    let mut source = MockConfigSource::new();
    source
        .expect_get_name()
        .times(1)
        .returning(|| Ok("https://api.gitlab.com/source".into()));
    config.set_auth_config_source(std::rc::Rc::new(source));

    let auth_helper = AuthHelper::new(io.clone() as std::rc::Rc<dyn IOInterface>, config);

    let err = auth_helper
        .store_auth(BStr::new(origin), StoreAuth::Prompt)
        .expect_err("expected a RuntimeException");
    assert!(err.is_instanceof::<RuntimeException>());

    // Mirrors PHP's `->with('Do you want to store credentials for '.$origin.' in '.
    // $configSourceName.' ? [Yn] ', $this->anything(), null, 'y')` verification on askAndValidate.
    assert_eq!(
        vec![(
            bformat!(
                "Do you want to store credentials for {origin} in {config_source_name} ? [Yn] "
            ),
            None,
            InputValue::String(BString::from("y")),
        )],
        io.ask_and_validate_calls()
    );
}

// Mirrors AuthHelperTest::testPromptAuthIfNeededGitLabNoAuthChange. `GitLab::authorizeOauth`
// falls back to the `gitlab-token` config entry after real `git config gitlab.accesstoken` /
// `gitlab.deploytoken.*` lookups miss (as they do in this repo's test checkout / CI, matching
// the same host-git-state dependency the upstream PHP test already carries), and stores the
// same username/password IOStub already returns. Since getAuthentication is a static stub, that
// looks like "no auth change" and AuthHelper raises a TransportException.
#[test]
fn test_prompt_auth_if_needed_git_lab_no_auth_change() {
    use crate::io_stub::IOStub;
    use shirabe::downloader::TransportException;

    let origin = "gitlab.com";

    let mut auth = IndexMap::new();
    auth.insert(
        bstr::BString::from("username"),
        Some(bstr::BString::from("gitlab-user")),
    );
    auth.insert(
        bstr::BString::from("password"),
        Some(bstr::BString::from("gitlab-password")),
    );
    let io = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(auth),
    );

    let mut gitlab_token = IndexMap::new();
    let mut token_entry = IndexMap::new();
    token_entry.insert(
        "username".into(),
        PhpMixed::string(BString::from("gitlab-user")),
    );
    token_entry.insert(
        "token".into(),
        PhpMixed::string(BString::from("gitlab-password")),
    );
    gitlab_token.insert("gitlab.com".into(), PhpMixed::Array(token_entry));

    let config = ConfigStubBuilder::new()
        .with("github-domains", PhpMixed::List(vec![]))
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .with("gitlab-token", PhpMixed::Array(gitlab_token))
        .build_shared();

    let mut auth_helper = AuthHelper::new(io.clone() as std::rc::Rc<dyn IOInterface>, config);

    let result = auth_helper.prompt_auth_if_needed(
        BStr::new("https://gitlab.com/acme/archive.zip"),
        BStr::new(origin),
        404,
        Some(BStr::new(
            "GitLab requires authentication and it was not provided",
        )),
        vec![],
        0,
        None,
    );

    let err = result.expect_err("expected a TransportException");
    assert!(err.is_instanceof::<TransportException>());

    assert_eq!(
        vec![(
            BString::from("gitlab.com"),
            BString::from("gitlab-user"),
            Some(BString::from("gitlab-password"))
        )],
        io.set_authentication_calls()
    );
}

#[test]
fn test_prompt_auth_if_needed_git_lab_ci_job_token_aborts_immediately() {
    use crate::io_stub::IOStub;
    use shirabe::downloader::TransportException;

    let origin = "gitlab.com";

    let mut auth = IndexMap::new();
    auth.insert(
        BString::from("username"),
        Some(BString::from("gitlab-ci-token")),
    );
    auth.insert(
        BString::from("password"),
        Some(BString::from("expired-job-token")),
    );
    let io = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(auth),
    );

    let mut token_entry = IndexMap::new();
    token_entry.insert(
        "username".into(),
        PhpMixed::string(BString::from("gitlab-ci-token")),
    );
    token_entry.insert(
        "token".into(),
        PhpMixed::string(BString::from("expired-job-token")),
    );
    let mut gitlab_token = IndexMap::new();
    gitlab_token.insert("gitlab.com".into(), PhpMixed::Array(token_entry));

    let config = ConfigStubBuilder::new()
        .with("github-domains", PhpMixed::List(vec![]))
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .with("gitlab-token", PhpMixed::Array(gitlab_token))
        .build_shared();

    let mut auth_helper = AuthHelper::new(io.clone() as std::rc::Rc<dyn IOInterface>, config);

    let err = auth_helper
        .prompt_auth_if_needed(
            BStr::new("https://gitlab.com/acme/archive.zip"),
            BStr::new(origin),
            404,
            Some(BStr::new(
                "GitLab requires authentication and it was not provided",
            )),
            vec![],
            0,
            None,
        )
        .expect_err("expected a TransportException");
    assert!(err.is_instanceof::<TransportException>());
    assert!(
        error_message(&err).contains_str(
            "Invalid credentials for 'https://gitlab.com/acme/archive.zip', aborting."
        )
    );

    // a job token cannot be renewed, so we must abort before GitLab::authorize_oauth swaps the slots
    assert!(io.set_authentication_calls().is_empty());
}

// Mirrors AuthHelperTest::testPromptAuthIfNeededMultipleBitbucketDownloads. The pre-seeded
// `bitbucket-oauth` config entry has a non-expired access-token, so `Bitbucket::request_token`
// resolves it from `get_token_from_config` without ever making a network call.
#[test]
fn test_prompt_auth_if_needed_multiple_bitbucket_downloads() {
    use crate::io_stub::IOStub;

    let origin = "bitbucket.org";

    let mut token_entry = IndexMap::new();
    token_entry.insert(
        "access-token".into(),
        PhpMixed::string(BString::from("bitbucket_access_token")),
    );
    token_entry.insert(
        "access-token-expiration".into(),
        PhpMixed::Int(time() + 1800),
    );
    let mut bitbucket_oauth = IndexMap::new();
    bitbucket_oauth.insert("bitbucket.org".into(), PhpMixed::Array(token_entry));

    let config = ConfigStubBuilder::new()
        .with("github-domains", PhpMixed::List(vec![]))
        .with("gitlab-domains", PhpMixed::List(vec![]))
        .with("bitbucket-oauth", PhpMixed::Array(bitbucket_oauth))
        .build_shared();

    let mut first_auth = IndexMap::new();
    first_auth.insert(
        bstr::BString::from("username"),
        Some(BString::from("bitbucket_client_id")),
    );
    first_auth.insert(
        bstr::BString::from("password"),
        Some(BString::from("bitbucket_client_secret")),
    );
    let io = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(first_auth),
    );

    let mut auth_helper = AuthHelper::new(io.clone() as std::rc::Rc<dyn IOInterface>, config);

    let result1 = auth_helper
        .prompt_auth_if_needed(
            BStr::new("https://bitbucket.org/workspace/repo1/get/hash1.zip"),
            BStr::new(origin),
            401,
            Some(BStr::new("HTTP/2 401 ")),
            vec![],
            0,
            None,
        )
        .unwrap();

    let mut second_auth = IndexMap::new();
    second_auth.insert(
        bstr::BString::from("username"),
        Some(bstr::BString::from("x-token-auth")),
    );
    second_auth.insert(
        bstr::BString::from("password"),
        Some(BString::from("bitbucket_access_token")),
    );
    io.set_get_authentication(second_auth);

    let result2 = auth_helper
        .prompt_auth_if_needed(
            BStr::new("https://bitbucket.org/workspace/repo2/get/hash2.zip"),
            BStr::new(origin),
            401,
            Some(BStr::new("HTTP/2 401 ")),
            vec![],
            0,
            None,
        )
        .unwrap();

    assert!(result1.retry);
    assert_eq!(StoreAuth::Bool(false), result1.store_auth);
    assert!(result2.retry);
    assert_eq!(StoreAuth::Bool(false), result2.store_auth);

    assert_eq!(
        vec![(
            BString::from("bitbucket.org"),
            BString::from("x-token-auth"),
            Some(BString::from("bitbucket_access_token"))
        )],
        io.set_authentication_calls()
    );

    // Mirrors PHP's `->expects($this->exactly(2))->method('hasAuthentication')->with($origin)`
    // and `->expects($this->exactly(2))->method('getAuthentication')` verification.
    assert_eq!(
        vec![BString::from(origin), BString::from(origin)],
        io.has_authentication_calls()
    );
    assert_eq!(
        vec![BString::from(origin), BString::from(origin)],
        io.get_authentication_calls()
    );
}

#[test]
fn test_add_authentication_header_with_custom_headers() {
    let mut f = set_up();
    let headers = vec![
        BString::from("Accept-Encoding: gzip"),
        BString::from("Connection: close"),
    ];
    let origin = BStr::new("example.org");
    let url = "https://example.org/packages.json";
    let custom_headers = vec![
        BString::from("API-TOKEN: abc123"),
        BString::from("X-CUSTOM-HEADER: value"),
    ];
    let headers_json = json_encode(&PhpMixed::List(
        custom_headers
            .iter()
            .map(|h| PhpMixed::string(h.clone()))
            .collect(),
    ))
    .unwrap();

    expects_authentication(
        &f.io,
        origin,
        headers_json.to_owned().as_bstr(),
        BStr::new("custom-headers"),
    );

    f.io.expects(
        vec![Expectation::text(
            "Using custom HTTP headers for authentication",
        )],
        true,
    )
    .unwrap();

    let mut expected_headers = headers.clone();
    expected_headers.extend(custom_headers);

    assert_eq!(
        expected_headers,
        f.auth_helper
            .add_authentication_header(headers, BStr::new(origin), BStr::new(url))
            .unwrap()
    );
}

#[test]
fn test_add_authentication_options_warns_and_ignores_non_string_custom_headers() {
    use crate::io_stub::IOStub;

    let origin = BStr::new("example.org");
    let io = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(IndexMap::from([
                (
                    BString::from("username"),
                    Some(BString::from(r#"{"X-Foo": 1, "X-Bar": ["a"]}"#)),
                ),
                (
                    BString::from("password"),
                    Some(BString::from("custom-headers")),
                ),
            ])),
    );
    let mut auth_helper = AuthHelper::new(
        io.clone() as std::rc::Rc<dyn IOInterface>,
        ConfigStubBuilder::new().build_shared(),
    );

    let options = auth_helper
        .add_authentication_options(
            IndexMap::new().try_into().unwrap(),
            origin,
            BStr::new("https://example.org/packages.json"),
        )
        .unwrap()
        .into_array();
    auth_helper
        .add_authentication_options(
            IndexMap::new().try_into().unwrap(),
            origin,
            BStr::new("https://example.org/p2/foo/bar.json"),
        )
        .unwrap();

    assert_eq!(
        Some(&PhpMixed::List(vec![])),
        options.get(B("http")).and_then(|http| http.get("header"))
    );

    // Mirrors the `expects(...)->method(...)->with(...)` verification of the PHPUnit mock.
    assert_eq!(
        vec![(
            BString::from(
                "<warning>Ignoring custom-headers authentication for example.org as it is not a list of header strings</warning>"
            ),
            true
        )],
        io.write_error_calls()
    );
    assert_eq!(
        vec![BString::from(origin), BString::from(origin)],
        io.has_authentication_calls()
    );
    assert_eq!(
        vec![BString::from(origin), BString::from(origin)],
        io.get_authentication_calls()
    );
}

#[test]
#[ignore = "silences the E_USER_DEPRECATED of addAuthenticationHeader with set_error_handler, \
which the shim does not have"]
fn test_add_authentication_header_is_working() {
    todo!()
}

#[test]
#[ignore = "asserts that the deprecated addAuthenticationHeader wrapper raises a RuntimeException \
through a set_error_handler converting E_USER_DEPRECATED, which the shim does not have"]
fn test_add_authentication_header_deprecation() {
    todo!()
}

#[test]
fn test_find_auth_origin() {
    use crate::io_stub::IOStub;

    for (origin, origin_result, origin_to_pass, origin_to_pass_result, expected_result) in
        find_auth_origin_provider()
    {
        let io = IOStub::new().with_has_authentication_callback(move |origin_in_the_call| {
            if origin == origin_in_the_call {
                return origin_result;
            }
            if origin_to_pass == origin_in_the_call {
                return origin_to_pass_result;
            }
            false
        });
        let auth_origin = AuthHelper::find_auth_origin(&io, origin_to_pass);
        assert_eq!(expected_result.map(BStr::to_owned), auth_origin);
    }
}

#[test]
fn test_prompt_auth_if_needed_multiple_github_downloads() {
    use crate::io_stub::IOStub;

    let origin = BStr::new("github.com");

    let config = ConfigStubBuilder::new()
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("github.com"))]),
        )
        .with("gitlab-domains", PhpMixed::List(vec![]))
        .build_shared();

    // a parallel request already obtained and stored the token
    let io = std::rc::Rc::new(IOStub::new().with_has_authentication(true));
    let mut auth_helper = AuthHelper::new(io.clone() as std::rc::Rc<dyn IOInterface>, config);

    let result = auth_helper
        .prompt_auth_if_needed(
            BStr::new("https://api.github.com/repos/symfony/process/zipball/abc"),
            origin,
            403,
            Some(BStr::new("HTTP/2 403 ")),
            vec![],
            0, // retry_count == 0 → sibling should silently retry
            None,
        )
        .unwrap();

    // therefore no interactive prompt must happen
    assert!(io.ask_calls().is_empty());
    assert!(io.ask_and_hide_answer_calls().is_empty());
    assert!(io.set_authentication_calls().is_empty());
    assert!(
        io.has_authentication_calls()
            .iter()
            .all(|call| call == origin)
    );

    assert!(result.retry);
    assert_eq!(StoreAuth::Bool(false), result.store_auth);
}

#[test]
fn test_prompt_auth_if_needed_reports_why_github_refused_the_token_when_not_interactive() {
    use crate::io_stub::IOStub;

    let config = ConfigStubBuilder::new()
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string("github.com")]),
        )
        .with("gitlab-domains", PhpMixed::List(vec![]))
        .build_shared();
    let io = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_is_interactive(false),
    );
    let mut auth_helper = AuthHelper::new(io.clone() as std::rc::Rc<dyn IOInterface>, config);

    let e = auth_helper
        .prompt_auth_if_needed(
            BStr::new("https://api.github.com/repos/acme/sdk/zipball/abc"),
            BStr::new("github.com"),
            403,
            Some(BStr::new("HTTP/2 403 ")),
            vec![],
            1,
            Some(BStr::new(
                r#"{"message":"`acme` forbids access via a personal access token (classic).","status":"403"}"#,
            )),
        )
        .unwrap_err();

    assert!(
        io.has_authentication_calls()
            .iter()
            .all(|call| call == "github.com")
    );
    assert!(e.catch::<shirabe::downloader::TransportException>().unwrap().get_message().contains_str("Could not authenticate against github.com: Could not fetch https://api.github.com/repos/acme/sdk/zipball/abc: `acme` forbids access via a personal access token (classic)."));
}

// Not in Composer's test suite.
#[test]
fn test_prompt_auth_if_needed_reports_the_exhausted_github_rate_limit() {
    use crate::io_stub::IOStub;

    let url = "https://api.github.com/repos/acme/sdk/zipball/abc";
    for (headers, expected) in [
        (
            vec!["X-RateLimit-Limit: 60", "X-RateLimit-Remaining: 0"],
            "GitHub API limit (60 calls/hr) is exhausted, could not fetch https://api.github.com/repos/acme/sdk/zipball/abc. Create a GitHub OAuth token to go over the API rate limit. You can also wait until ? for the rate limit to reset.",
        ),
        (
            vec!["X-RateLimit-Remaining: 0"],
            "GitHub API limit (0 calls/hr) is exhausted",
        ),
    ] {
        let config = ConfigStubBuilder::new()
            .with(
                "github-domains",
                PhpMixed::List(vec![PhpMixed::string("github.com")]),
            )
            .with("gitlab-domains", PhpMixed::List(vec![]))
            .build_shared();
        let io = std::rc::Rc::new(IOStub::new().with_is_interactive(false));
        let mut auth_helper = AuthHelper::new(io as std::rc::Rc<dyn IOInterface>, config);

        let e = auth_helper
            .prompt_auth_if_needed(
                BStr::new(url),
                BStr::new("github.com"),
                403,
                Some(BStr::new("HTTP/2 403 ")),
                headers.into_iter().map(BString::from).collect(),
                1,
                None,
            )
            .unwrap_err();
        assert!(error_message(&e).contains_str(expected), "{e:?}");
    }
}

fn find_auth_origin_provider() -> Vec<(
    &'static BStr,
    bool,
    &'static BStr,
    bool,
    Option<&'static BStr>,
)> {
    vec![
        (
            BStr::new("github.com"),
            true,
            BStr::new("github.com"),
            true,
            Some(BStr::new("github.com")),
        ),
        (
            BStr::new("github.com"),
            true,
            BStr::new("api.github.com"),
            false,
            Some(BStr::new("github.com")),
        ),
        (
            BStr::new("bitbucket.org"),
            true,
            BStr::new("bitbucket.org"),
            false,
            Some(BStr::new("bitbucket.org")),
        ),
        (
            BStr::new("bitbucket.org"),
            true,
            BStr::new("api.bitbucket.org"),
            false,
            Some(BStr::new("bitbucket.org")),
        ),
        (
            BStr::new("bitbucket.org"),
            false,
            BStr::new("bitbucket.org"),
            false,
            None,
        ),
        (
            BStr::new("gitlab.com"),
            true,
            BStr::new("api.gitlab.com"),
            false,
            None,
        ),
    ]
}

#[test]
fn test_strip_credential_headers_on_redirect() {
    let options_with = |header: PhpMixed| {
        let mut options = StreamContextOptions::new();
        options.http_mut().set_header(header);
        options
    };
    let strip = |options: &StreamContextOptions, to_url: &BStr| {
        AuthHelper::strip_credential_headers_on_redirect(
            options.clone(),
            BStr::new("https://example.org/a"),
            to_url,
        )
    };
    let list = |headers: &[&BStr]| {
        PhpMixed::List(
            headers
                .iter()
                .map(|header| PhpMixed::string(*header))
                .collect(),
        )
    };
    let options = options_with(list(&[
        BStr::new("Authorization: Bearer abc"),
        BStr::new("Proxy-Authorization: Basic xyz"),
        BStr::new("Cookie: a=b"),
        BStr::new("Accept: */*"),
    ]));

    assert_eq!(
        options.to_array(),
        strip(&options, BStr::new("https://EXAMPLE.org:443/b")).to_array()
    );
    assert_eq!(
        Some(&list(&[
            BStr::new("Proxy-Authorization: Basic xyz"),
            BStr::new("Accept: */*"),
        ])),
        strip(&options, BStr::new("https://example.net/b"))
            .http()
            .unwrap()
            .header()
    );

    let string_headers = options_with(PhpMixed::string("Accept: */*\nAuthorization: Bearer abc"));
    assert_eq!(
        Some(&list(&[BStr::new("Accept: */*")])),
        strip(&string_headers, BStr::new("http://example.org/b"))
            .http()
            .unwrap()
            .header()
    );
}
