//! ref: composer/tests/Composer/Test/Util/GitLabCiJobTokenAuthenticationTest.php sha1:875df2c163468dded1ad54931bd521deeb2bcbb3

use crate::process_executor_mock::{cmd_full, get_process_executor_mock};
use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{BufferIO, IOInterface};
use shirabe::util::{AuthHelper, GitLab, MockHandler};
use shirabe_php_shim::{PhpMixed, base64_encode, bformat, implode, php_str};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

const ORIGIN: &BStr = php_str(b"gitlab.example.com");
const JOB_TOKEN: &BStr = php_str(b"job-token-value");

#[derive(Debug, Clone, Copy, PartialEq)]
enum AcceptedAuth {
    BasicAuth,
    JobTokenHeader,
}

/// ref: GitLabCiJobTokenAuthenticationTest::urlProvider
fn url_provider() -> Vec<(&'static BStr, &'static BStr, AcceptedAuth)> {
    vec![
        (
            BStr::new("registry: group packages.json"),
            BStr::new(
                "https://gitlab.example.com/api/v4/group/123/-/packages/composer/packages.json",
            ),
            AcceptedAuth::BasicAuth,
        ),
        (
            BStr::new("registry: group p2 provider"),
            BStr::new(
                "https://gitlab.example.com/api/v4/group/123/-/packages/composer/p2/acme/package.json",
            ),
            AcceptedAuth::BasicAuth,
        ),
        (
            BStr::new("registry: project dist archive"),
            BStr::new(
                "https://gitlab.example.com/api/v4/projects/123/packages/composer/archives/acme/package.zip?sha=abc123",
            ),
            AcceptedAuth::BasicAuth,
        ),
        (
            BStr::new("repository API: archive"),
            BStr::new(
                "https://gitlab.example.com/api/v4/projects/acme%2Fpackage/repository/archive.zip?sha=abc123",
            ),
            AcceptedAuth::JobTokenHeader,
        ),
        (
            BStr::new("repository API: raw file"),
            BStr::new(
                "https://gitlab.example.com/api/v4/projects/acme%2Fpackage/repository/files/composer%2Ejson/raw?ref=abc123",
            ),
            AcceptedAuth::JobTokenHeader,
        ),
        (
            BStr::new("repository API: tags"),
            BStr::new(
                "https://gitlab.example.com/api/v4/projects/acme%2Fpackage/repository/tags?per_page=100",
            ),
            AcceptedAuth::JobTokenHeader,
        ),
        (
            BStr::new("job artifacts"),
            BStr::new(
                "https://gitlab.example.com/api/v4/projects/123/jobs/artifacts/main/download?job=build",
            ),
            AcceptedAuth::JobTokenHeader,
        ),
    ]
}

/// ref: GitLabCiJobTokenAuthenticationTest::createConfig
fn create_config(auth_config: IndexMap<BString, PhpMixed>) -> std::rc::Rc<Config> {
    let mut section = IndexMap::from([(
        BString::from("gitlab-domains"),
        PhpMixed::List(vec![PhpMixed::string(ORIGIN)]),
    )]);
    section.extend(auth_config);

    let config = Config::new(false, None);
    config.merge(
        &IndexMap::from([(BString::from("config"), PhpMixed::Array(section))]),
        Config::SOURCE_UNKNOWN,
    );

    std::rc::Rc::new(config)
}

/// `[$key => [self::ORIGIN => $credentials]]`
fn auth_config(key: &BStr, credentials: PhpMixed) -> IndexMap<BString, PhpMixed> {
    IndexMap::from([(
        key.to_owned(),
        PhpMixed::Array(IndexMap::from([(ORIGIN.to_owned(), credentials)])),
    )])
}

/// `['username' => 'gitlab-ci-token', $token_key => self::JOB_TOKEN]`
fn job_token_credentials(token_key: &BStr) -> PhpMixed {
    PhpMixed::Array(IndexMap::from([
        (
            BString::from("username"),
            PhpMixed::string("gitlab-ci-token"),
        ),
        (token_key.to_owned(), PhpMixed::string(JOB_TOKEN)),
    ]))
}

fn buffer_io(config: &Config) -> std::rc::Rc<dyn IOInterface> {
    let io = BufferIO::new("", VERBOSITY_NORMAL, None).unwrap();
    io.load_configuration(config).unwrap();

    std::rc::Rc::new(io)
}

fn headers_for(auth_helper: &mut AuthHelper, url: &BStr) -> Vec<BString> {
    auth_helper
        .add_authentication_options(IndexMap::new().try_into().unwrap(), ORIGIN, url)
        .unwrap()
        .into_array()
        .get(B("http"))
        .and_then(|http| http.get("header"))
        .unwrap()
        .values()
        .into_iter()
        .map(|header| header.as_string().unwrap().to_owned())
        .collect()
}

/// GitLab accepts job tokens only via basic auth on the Composer registry (lib/api/composer_packages.rb)
/// and only via the JOB-TOKEN header on the repository and job artifacts APIs.
fn fake_git_lab_accepts_job_token(accepted_auth: AcceptedAuth, headers: &[BString]) -> bool {
    if accepted_auth == AcceptedAuth::BasicAuth {
        return headers.contains(&bformat!(
            "Authorization: Basic {}",
            base64_encode(bformat!("gitlab-ci-token:{JOB_TOKEN}"))
        ));
    }

    headers.contains(&bformat!("JOB-TOKEN: {JOB_TOKEN}"))
}

fn assert_job_token_is_accepted(
    label: &BStr,
    url: &BStr,
    accepted_auth: AcceptedAuth,
    headers: &[BString],
) {
    assert!(
        fake_git_lab_accepts_job_token(accepted_auth, headers),
        "case: {}: GitLab would reject the headers sent for {}: {}",
        label.display_lossy(),
        url.display_lossy(),
        implode(", ", headers).display_lossy()
    );
}

#[test]
fn test_job_token_from_gitlab_token_config_is_accepted_by_git_lab() {
    for (label, url, accepted_auth) in url_provider() {
        let config = create_config(auth_config(
            BStr::new("gitlab-token"),
            job_token_credentials(BStr::new("token")),
        ));
        let io = buffer_io(&config);
        let mut auth_helper = AuthHelper::new(io, config);

        let headers = headers_for(&mut auth_helper, url);

        assert_job_token_is_accepted(label, url, accepted_auth, &headers);
    }
}

/// Mixed vcs + registry setup on one host, where GitLab::authorize_oauth swaps the credential slots
#[test]
fn test_job_token_after_authorize_oauth_is_accepted_by_git_lab() {
    for (label, url, accepted_auth) in url_provider() {
        let config = create_config(auth_config(
            BStr::new("gitlab-token"),
            job_token_credentials(BStr::new("token")),
        ));
        let io = buffer_io(&config);
        let mut auth_helper = AuthHelper::new(io.clone(), config.clone());

        let (process, _process_guard) = get_process_executor_mock(
            vec![
                cmd_full(["git", "config", "gitlab.accesstoken"], 1, "", ""),
                cmd_full(["git", "config", "gitlab.deploytoken.user"], 1, "", ""),
            ],
            false,
            MockHandler::default(),
        );

        let mut git_lab = GitLab::new(io.clone(), config, Some(process), None).unwrap();
        assert!(git_lab.authorize_oauth(ORIGIN).unwrap());

        let auth = io.get_authentication(ORIGIN);
        assert_eq!(
            Some(&Some(BString::from("gitlab-ci-token"))),
            auth.get(B("password")),
            "authorizeOAuth should have swapped the credential slots"
        );

        let headers = headers_for(&mut auth_helper, url);

        assert_job_token_is_accepted(label, url, accepted_auth, &headers);
    }
}

#[test]
fn test_job_token_from_http_basic_config_is_accepted_by_git_lab() {
    for (label, url, accepted_auth) in url_provider() {
        let config = create_config(auth_config(
            BStr::new("http-basic"),
            job_token_credentials(BStr::new("password")),
        ));
        let io = buffer_io(&config);
        let mut auth_helper = AuthHelper::new(io, config);

        let headers = headers_for(&mut auth_helper, url);

        assert_job_token_is_accepted(label, url, accepted_auth, &headers);
    }
}

/// A plain string gitlab-token is a personal access token and must keep using PRIVATE-TOKEN.
#[test]
fn test_personal_access_token_still_uses_private_token_header() {
    let config = create_config(auth_config(
        BStr::new("gitlab-token"),
        PhpMixed::string("pat-value"),
    ));
    let io = buffer_io(&config);
    let mut auth_helper = AuthHelper::new(io, config);

    for url in [
        BStr::new("https://gitlab.example.com/api/v4/group/123/-/packages/composer/packages.json"),
        BStr::new(
            "https://gitlab.example.com/api/v4/projects/acme%2Fpackage/repository/archive.zip?sha=abc123",
        ),
    ] {
        let headers = headers_for(&mut auth_helper, url);

        assert!(headers.contains(&BString::from("PRIVATE-TOKEN: pat-value")));
    }
}
