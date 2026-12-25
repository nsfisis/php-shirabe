//! ref: composer/tests/Composer/Test/Util/GitTest.php sha1:28acd409e7f49666c973ccf7b13f56d92b7382a3

use crate::config_stub::ConfigStubBuilder;
use crate::http_downloader_mock::{expect_full, get_http_downloader_mock};
use crate::io_stub::IOStub;
use crate::process_executor_mock::{cmd, cmd_full, get_process_executor_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::{Config, ConfigSourceInterface};
use shirabe::io::IOInterface;
use shirabe::util::{
    CommandLine, Filesystem, Git, HttpDownloaderMockHandler, MockExpectation, MockHandler,
    Platform, ProcessExecutor,
};
use shirabe_php_shim::{
    Catch as _, CmpOp, InvalidArgumentException, PhpMixed, RuntimeException, ToPhpString, bformat,
    display_to_bytes, error_message, path_from_bytes, version_compare,
};

// No-op ConfigSourceInterface, equivalent to PHPUnit's
// `getMockBuilder(Config::class)` auto-stubbing getConfigSource/getAuthConfigSource:
// the Bitbucket OAuth flow writes the token through these, but GitTest never asserts
// on them.
#[derive(Debug)]
struct NullConfigSource;

impl ConfigSourceInterface for NullConfigSource {
    fn add_repository(
        &self,
        _name: &bstr::BStr,
        _config: PhpMixed,
        _append: bool,
    ) -> anyhow::Result<()> {
        unreachable!()
    }
    fn insert_repository(
        &self,
        _name: &bstr::BStr,
        _config: PhpMixed,
        _reference_name: &bstr::BStr,
        _offset: i64,
    ) -> anyhow::Result<()> {
        unreachable!()
    }
    fn set_repository_url(&self, _name: &bstr::BStr, _url: &bstr::BStr) -> anyhow::Result<()> {
        unreachable!()
    }
    fn remove_repository(&self, _name: &bstr::BStr) -> anyhow::Result<()> {
        unreachable!()
    }
    fn add_config_setting(&self, _name: &bstr::BStr, _value: PhpMixed) -> anyhow::Result<()> {
        Ok(())
    }
    fn remove_config_setting(&self, _name: &bstr::BStr) -> anyhow::Result<()> {
        Ok(())
    }
    fn add_property(&self, _name: &bstr::BStr, _value: PhpMixed) -> anyhow::Result<()> {
        unreachable!()
    }
    fn remove_property(&self, _name: &bstr::BStr) -> anyhow::Result<()> {
        unreachable!()
    }
    fn add_link(
        &self,
        _type: &bstr::BStr,
        _name: &bstr::BStr,
        _value: &bstr::BStr,
    ) -> anyhow::Result<()> {
        unreachable!()
    }
    fn remove_link(&self, _type: &bstr::BStr, _name: &bstr::BStr) -> anyhow::Result<()> {
        unreachable!()
    }
    fn get_name(&self) -> anyhow::Result<bstr::BString> {
        Ok("null".into())
    }
}

fn build_git(io: IOStub, config: Config, process: std::rc::Rc<ProcessExecutor>) -> Git {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(io);
    let config = std::rc::Rc::new(config);
    let fs = std::rc::Rc::new(Filesystem::new(None));
    Git::new(io, config, process, fs)
}

fn mock_config(protocol: &BStr) -> Config {
    ConfigStubBuilder::new()
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("github.com"))]),
        )
        .with(
            "github-protocols",
            PhpMixed::List(vec![PhpMixed::string(protocol.to_php_string())]),
        )
        .build()
}

fn mock_sync_mirror_config() -> Config {
    ConfigStubBuilder::new()
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("github.com"))]),
        )
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .with(
            "github-protocols",
            PhpMixed::List(vec![PhpMixed::string(BString::from("https"))]),
        )
        .build()
}

// publicGithubNoCredentialsProvider: ['ssh', 'git@github.com:acme/repo']
#[test]
fn test_run_command_public_git_hub_repository_not_initial_clone_ssh() {
    let expected_url = "git@github.com:acme/repo";
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
        Box::new(move |url: &bstr::BStr| {
            assert_eq!(expected_url, url);
            CommandLine::Shell(BString::from("git command"))
        });

    let config = mock_config(BStr::new("ssh"));

    let (process, _guard) =
        get_process_executor_mock(vec![cmd("git command")], true, MockHandler::default());

    let mut git = build_git(IOStub::new(), config, process);

    git.__run_command(
        vec![command_callable],
        "https://github.com/acme/repo".into(),
        None,
        true,
        (),
    )
    .unwrap();
}

// publicGithubNoCredentialsProvider: ['https', 'https://github.com/acme/repo']
#[test]
fn test_run_command_public_git_hub_repository_not_initial_clone_https() {
    let expected_url = "https://github.com/acme/repo";
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
        Box::new(move |url: &bstr::BStr| {
            assert_eq!(expected_url, url);
            CommandLine::Shell(BString::from("git command"))
        });

    let config = mock_config(BStr::new("https"));

    let (process, _guard) =
        get_process_executor_mock(vec![cmd("git command")], true, MockHandler::default());

    let mut git = build_git(IOStub::new(), config, process);

    git.__run_command(
        vec![command_callable],
        "https://github.com/acme/repo".into(),
        None,
        true,
        (),
    )
    .unwrap();
}

#[test]
fn test_run_command_private_git_hub_repository_not_initial_clone_not_interactive_without_authentication()
 {
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> = Box::new(|url: &bstr::BStr| {
        assert_eq!("https://github.com/acme/repo", url);
        CommandLine::Shell(BString::from("git command"))
    });

    let config = mock_config(BStr::new("https"));

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full("git command", 1, "", ""),
            cmd_full(vec!["git", "--version"], 0, "", ""),
        ],
        true,
        MockHandler::default(),
    );

    let mut git = build_git(IOStub::new(), config, process);

    let result = git.__run_command(
        vec![command_callable],
        "https://github.com/acme/repo".into(),
        None,
        true,
        (),
    );

    let err = result.expect_err("expected a RuntimeException");
    assert!(err.is_instanceof::<RuntimeException>());
}

// privateGithubWithCredentialsProvider helper.
fn run_command_private_github_with_authentication(
    git_url: &BStr,
    protocol: &BStr,
    git_hub_token: &BStr,
    expected_url: &BStr,
    expected_failures_before_success: usize,
) {
    let expected_url_owned = expected_url.to_php_string();
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
        Box::new(move |url: &bstr::BStr| {
            if url != expected_url_owned {
                return CommandLine::Shell(BString::from("git command failing"));
            }
            CommandLine::Shell(BString::from("git command ok"))
        });

    let config = mock_config(protocol);

    let mut expected_calls: Vec<MockExpectation> = Vec::new();
    for _ in 0..expected_failures_before_success {
        expected_calls.push(cmd_full("git command failing", 1, "", ""));
    }
    expected_calls.push(cmd_full("git command ok", 0, "", ""));

    let (process, _guard) = get_process_executor_mock(expected_calls, true, MockHandler::default());

    let mut auth: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
    auth.insert(
        BString::from("username"),
        Some(bstr::BString::from("token")),
    );
    auth.insert(
        BString::from("password"),
        Some(bstr::BString::from(git_hub_token)),
    );

    let io = IOStub::new()
        .with_is_interactive(false)
        .with_has_authentication(true)
        .with_get_authentication(auth);

    let mut git = build_git(io, config, process);

    git.__run_command(vec![command_callable], git_url, None, true, ())
        .unwrap();
}

#[test]
fn test_run_command_private_git_hub_repository_not_initial_clone_not_interactive_with_authentication_ssh()
 {
    run_command_private_github_with_authentication(
        BStr::new("git@github.com:acme/repo.git"),
        BStr::new("ssh"),
        BStr::new("MY_GITHUB_TOKEN"),
        BStr::new("https://token:MY_GITHUB_TOKEN@github.com/acme/repo.git"),
        1,
    );
}

#[test]
fn test_run_command_private_git_hub_repository_not_initial_clone_not_interactive_with_authentication_https()
 {
    run_command_private_github_with_authentication(
        BStr::new("https://github.com/acme/repo"),
        BStr::new("https"),
        BStr::new("MY_GITHUB_TOKEN"),
        BStr::new("https://token:MY_GITHUB_TOKEN@github.com/acme/repo.git"),
        2,
    );
}

// privateBitbucketWithCredentialsProvider helper.
fn run_command_private_bitbucket_with_authentication(
    git_url: &BStr,
    bitbucket_token: Option<&BStr>,
    expected_url: &BStr,
    expected_failures_before_success: usize,
    bitbucket_git_auth_calls: usize,
) {
    let expected_url_owned = expected_url.to_php_string();
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
        Box::new(move |url: &bstr::BStr| {
            if url != expected_url_owned {
                return CommandLine::Shell(BString::from("git command failing"));
            }
            CommandLine::Shell(BString::from("git command ok"))
        });

    let config = ConfigStubBuilder::new()
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("github.com"))]),
        )
        .build();

    let mut expected_calls: Vec<MockExpectation> = Vec::new();
    for _ in 0..expected_failures_before_success {
        expected_calls.push(cmd_full("git command failing", 1, "", ""));
    }
    if bitbucket_git_auth_calls > 0 {
        for _ in 0..bitbucket_git_auth_calls {
            expected_calls.push(cmd_full(
                vec!["git", "config", "bitbucket.accesstoken"],
                1,
                "",
                "",
            ));
        }
    }
    expected_calls.push(cmd_full("git command ok", 0, "", ""));

    let (process, _guard) = get_process_executor_mock(expected_calls, true, MockHandler::default());

    let mut io = IOStub::new().with_is_interactive(false);
    if let Some(token) = bitbucket_token {
        let mut auth: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
        auth.insert(
            BString::from("username"),
            Some(bstr::BString::from("token")),
        );
        auth.insert(BString::from("password"), Some(bstr::BString::from(token)));
        io = io
            .with_has_authentication(true)
            .with_get_authentication(auth);
    }

    let mut git = build_git(io, config, process);

    git.__run_command(vec![command_callable], git_url, None, true, ())
        .unwrap();
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_ssh_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("git@bitbucket.org:acme/repo.git"),
        Some(BStr::new("MY_BITBUCKET_TOKEN")),
        BStr::new("https://token:MY_BITBUCKET_TOKEN@bitbucket.org/acme/repo.git"),
        1,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_https_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("https://bitbucket.org/acme/repo"),
        Some(BStr::new("MY_BITBUCKET_TOKEN")),
        BStr::new("https://token:MY_BITBUCKET_TOKEN@bitbucket.org/acme/repo.git"),
        1,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_https_git_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("https://bitbucket.org/acme/repo.git"),
        Some(BStr::new("MY_BITBUCKET_TOKEN")),
        BStr::new("https://token:MY_BITBUCKET_TOKEN@bitbucket.org/acme/repo.git"),
        1,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_ssh_no_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("git@bitbucket.org:acme/repo.git"),
        None,
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        1,
        1,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_https_no_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("https://bitbucket.org/acme/repo"),
        None,
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        1,
        1,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_https_git_no_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("https://bitbucket.org/acme/repo.git"),
        None,
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        1,
        1,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_atat_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("https://bitbucket.org/acme/repo.git"),
        Some(BStr::new("ATAT_BITBUCKET_API_TOKEN")),
        BStr::new(
            "https://x-bitbucket-api-token-auth:ATAT_BITBUCKET_API_TOKEN@bitbucket.org/acme/repo.git",
        ),
        1,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_ssh_subdomain_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        Some(BStr::new("MY_BITBUCKET_TOKEN")),
        BStr::new("https://token:MY_BITBUCKET_TOKEN@bitbucket.org/acme/repo.git"),
        1,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_ssh_subdomain_no_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        None,
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        0,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_ssh_scheme_no_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("ssh://git@bitbucket.org/acme/repo"),
        None,
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        1,
        1,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_not_interactive_with_authentication_ssh_scheme_subdomain_token()
 {
    run_command_private_bitbucket_with_authentication(
        BStr::new("ssh://git@ssh.bitbucket.org/acme/repo.git"),
        Some(BStr::new("MY_BITBUCKET_TOKEN")),
        BStr::new("https://token:MY_BITBUCKET_TOKEN@bitbucket.org/acme/repo.git"),
        1,
        0,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_does_not_retry_same_ssh_url() {
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> = Box::new(|url: &bstr::BStr| {
        assert_eq!("git@ssh.bitbucket.org:acme/repo.git", url);

        CommandLine::Shell(BString::from("git command failing"))
    });

    let config = ConfigStubBuilder::new()
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("github.com"))]),
        )
        .build();

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full("git command failing", 1, "", ""),
            cmd_full(vec!["git", "config", "bitbucket.accesstoken"], 1, "", ""),
            cmd_full(vec!["git", "--version"], 0, "", ""),
        ],
        true,
        MockHandler::default(),
    );

    let mut git = build_git(IOStub::new().with_is_interactive(false), config, process);

    let err = git
        .__run_command(
            vec![command_callable],
            BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
            None,
            true,
            (),
        )
        .unwrap_err();
    assert!(err.is_instanceof::<RuntimeException>());
}

// privateBitbucketWithOauthProvider helper.
fn run_command_private_bitbucket_interactive_with_oauth(
    git_url: &BStr,
    expected_url: &BStr,
    initial_config: Option<(&BStr, &BStr)>,
) {
    let expected_url_owned = expected_url.to_php_string();
    let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
        Box::new(move |url: &bstr::BStr| {
            if url != expected_url_owned {
                return CommandLine::Shell(BString::from("git command failing"));
            }
            CommandLine::Shell(BString::from("git command ok"))
        });

    let config = ConfigStubBuilder::new()
        .with(
            "gitlab-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("gitlab.com"))]),
        )
        .with(
            "github-domains",
            PhpMixed::List(vec![PhpMixed::string(BString::from("github.com"))]),
        )
        .build();
    config.set_config_source(std::rc::Rc::new(NullConfigSource));
    config.set_auth_config_source(std::rc::Rc::new(NullConfigSource));

    let mut expected_calls: Vec<MockExpectation> = Vec::new();
    expected_calls.push(cmd_full("git command failing", 1, "", ""));
    if initial_config.is_some() {
        expected_calls.push(cmd_full("git command failing", 1, "", ""));
    } else {
        expected_calls.push(cmd_full(
            vec!["git", "config", "bitbucket.accesstoken"],
            1,
            "",
            "",
        ));
    }
    expected_calls.push(cmd_full("git command ok", 0, "", ""));

    let (process, _guard) = get_process_executor_mock(expected_calls, true, MockHandler::default());

    let mut hidden_answers: IndexMap<BString, BString> = IndexMap::new();
    hidden_answers.insert(
        BString::from("Consumer Key (hidden): "),
        BString::from("my-consumer-key"),
    );
    hidden_answers.insert(
        BString::from("Consumer Secret (hidden): "),
        BString::from("my-consumer-secret"),
    );

    let mut io = IOStub::new()
        .with_is_interactive(true)
        .with_ask_confirmation(true)
        .with_ask_and_hide_answer_responses(hidden_answers);
    if let Some((username, password)) = initial_config {
        io = io.with_authentication("bitbucket.org", username, Some(password.to_php_string()));
    }

    let (downloader, _http_guard) = get_http_downloader_mock(
        vec![expect_full(
            "https://bitbucket.org/site/oauth2/access_token",
            None,
            200,
            r#"{"expires_in": 600, "access_token": "my-access-token"}"#,
            vec![],
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut git = build_git(io, config, process);
    git.set_http_downloader(downloader);

    git.__run_command(vec![command_callable], git_url, None, true, ())
        .unwrap();
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_interactive_with_oauth_ssh_subdomain()
 {
    run_command_private_bitbucket_interactive_with_oauth(
        BStr::new("git@ssh.bitbucket.org:acme/repo.git"),
        BStr::new("https://x-token-auth:my-access-token@bitbucket.org/acme/repo.git"),
        None,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_interactive_with_oauth_ssh_scheme_subdomain()
 {
    run_command_private_bitbucket_interactive_with_oauth(
        BStr::new("ssh://git@ssh.bitbucket.org/acme/repo.git"),
        BStr::new("https://x-token-auth:my-access-token@bitbucket.org/acme/repo.git"),
        None,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_interactive_with_oauth_ssh() {
    run_command_private_bitbucket_interactive_with_oauth(
        BStr::new("git@bitbucket.org:acme/repo.git"),
        BStr::new("https://x-token-auth:my-access-token@bitbucket.org/acme/repo.git"),
        None,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_interactive_with_oauth_https_git()
 {
    run_command_private_bitbucket_interactive_with_oauth(
        BStr::new("https://bitbucket.org/acme/repo.git"),
        BStr::new("https://x-token-auth:my-access-token@bitbucket.org/acme/repo.git"),
        None,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_interactive_with_oauth_https() {
    run_command_private_bitbucket_interactive_with_oauth(
        BStr::new("https://bitbucket.org/acme/repo"),
        BStr::new("https://x-token-auth:my-access-token@bitbucket.org/acme/repo.git"),
        None,
    );
}

#[test]
fn test_run_command_private_bitbucket_repository_not_initial_clone_interactive_with_oauth_preconfigured()
 {
    run_command_private_bitbucket_interactive_with_oauth(
        BStr::new("git@bitbucket.org:acme/repo.git"),
        BStr::new("https://x-token-auth:my-access-token@bitbucket.org/acme/repo.git"),
        Some((
            BStr::new("someuseralsoswappedfortoken"),
            BStr::new("little green men"),
        )),
    );
}

#[test]
#[serial_test::serial]
fn test_sync_mirror_sanitizes_url_after_initial_clone() {
    for url in credential_url_provider() {
        run_sync_mirror_sanitizes_url_after_initial_clone(url);
    }
}

fn run_sync_mirror_sanitizes_url_after_initial_clone(url: &BStr) {
    let non_existent_dir = std::env::temp_dir()
        .join(path_from_bytes(&bformat!(
            "composer-test-nonexistent-{}",
            rand_hex()
        )))
        .to_php_string();

    let config = mock_sync_mirror_config();

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(
                vec![
                    BStr::new("git"),
                    BStr::new("clone"),
                    BStr::new("--mirror"),
                    BStr::new("--"),
                    url,
                    non_existent_dir.as_bstr(),
                ],
                0,
                "",
                "",
            ),
            cmd_full(vec!["git", "remote", "-v"], 0, "", ""),
            cmd_full(
                vec![
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.com/repo.git",
                ],
                0,
                "",
                "",
            ),
        ],
        true,
        MockHandler::default(),
    );

    let mut git = build_git(IOStub::new(), config, process);

    let result = git
        .sync_mirror(url, path_from_bytes(&non_existent_dir))
        .unwrap();

    assert!(result);
}

fn credential_url_provider() -> Vec<&'static BStr> {
    vec![
        BStr::new("https://user:secret@example.com/repo.git"),
        // a bare token in the user slot has no colon to key off
        BStr::new("https://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB@example.com/repo.git"),
        // a password containing @ must not leave its tail behind
        BStr::new("https://user:sec@ret@example.com/repo.git"),
    ]
}

#[test]
#[serial_test::serial]
fn test_sync_mirror_sanitizes_url_even_after_failed_update() {
    let dir = std::env::temp_dir().to_php_string();

    let config = mock_sync_mirror_config();

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(vec!["git", "rev-parse", "--git-dir"], 0, ".\n", ""),
            cmd_full(vec!["git", "remote", "-v"], 0, "", ""),
            cmd_full(
                vec![
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://user:secret@example.com/repo.git",
                ],
                0,
                "",
                "",
            ),
            cmd_full(
                vec![
                    "git",
                    "-c",
                    "remote.origin.followRemoteHEAD=always",
                    "remote",
                    "update",
                    "--prune",
                    "origin",
                ],
                1,
                "",
                "",
            ),
            cmd_full(vec!["git", "--version"], 0, "", ""),
            cmd_full(vec!["git", "remote", "-v"], 0, "", ""),
            cmd_full(
                vec![
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.com/repo.git",
                ],
                0,
                "",
                "",
            ),
        ],
        true,
        MockHandler::default(),
    );

    let mut git = build_git(IOStub::new(), config, process);

    let result = git
        .sync_mirror(
            "https://user:secret@example.com/repo.git".into(),
            path_from_bytes(&dir),
        )
        .unwrap();

    assert!(!result);
}

#[test]
fn test_run_command_accepts_valid_ssh_urls() {
    for url in valid_ssh_url_provider() {
        let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
            Box::new(move |cmd_url: &bstr::BStr| {
                assert_eq!(url, cmd_url);

                CommandLine::Shell(BString::from("git command"))
            });

        let (process, _guard) =
            get_process_executor_mock(vec![cmd("git command")], true, MockHandler::default());
        let mut git = build_git(IOStub::new(), mock_config(BStr::new("ssh")), process);

        git.__run_command(vec![command_callable], url, None, true, ())
            .unwrap_or_else(|e| panic!("{url:?}: {e:?}"));
    }
}

fn valid_ssh_url_provider() -> Vec<&'static BStr> {
    vec![
        BStr::new("ssh://git@example.com:2222/acme/repo.git"),
        BStr::new("ssh://git@example.com/acme/repo.git"),
        BStr::new("ssh://git@[::1]:2222/acme/repo.git"),
        BStr::new("ssh://git@[2001:db8::1]/acme/repo.git"),
        BStr::new("ssh://git@example.com/acme/re:po.git"),
        BStr::new("ssh://example.com/acme/repo@v1:x.git"),
    ]
}

#[test]
fn test_run_command_rejects_ssh_urls_without_port_number() {
    for url in invalid_ssh_url_provider() {
        let command_callable: Box<dyn Fn(&bstr::BStr) -> CommandLine> =
            Box::new(|_: &bstr::BStr| CommandLine::Shell(BString::from("git command")));

        let (process, _guard) = get_process_executor_mock(vec![], false, MockHandler::default());
        let mut git = build_git(IOStub::new(), mock_config(BStr::new("ssh")), process);

        let e = git
            .__run_command(vec![command_callable], url, None, true, ())
            .unwrap_err();
        assert!(
            e.is_instanceof::<InvalidArgumentException>(),
            "{url:?}: {e:?}"
        );
        assert!(
            error_message(&e).contains_str("ssh URLs should have a port number after \":\""),
            "{url:?}: {e:?}"
        );
    }
}

fn invalid_ssh_url_provider() -> Vec<&'static BStr> {
    vec![
        BStr::new("ssh://git@example.com:acme/repo.git"),
        BStr::new("ssh://git@[::1]:acme/repo.git"),
        BStr::new("ssh://git@example.com:22abc/acme/repo.git"),
    ]
}

#[test]
#[serial_test::serial]
fn test_clean_env_disables_repository_fsmonitor() {
    struct Restore {
        version: Option<Option<BString>>,
        env: Vec<(&'static BStr, Option<BString>)>,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            for (var, value) in &self.env {
                match value {
                    None => Platform::clear_env(var).unwrap(),
                    Some(value) => Platform::put_env(var, value).unwrap(),
                }
            }
            Git::__restore_version(self.version.clone());
        }
    }

    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    let mut restore = Restore {
        version: Git::__cached_version(),
        env: vec![],
    };
    Git::__reset_version();
    let version = Git::get_version(&process).unwrap();
    if version.is_none_or(|version| version_compare(&version, "2.31.0", CmpOp::Lt)) {
        eprintln!("skipped: git 2.31+ is required");
        return;
    }

    for var in [
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_VALUE_0",
        "GIT_TERMINAL_PROMPT",
        "GIT_ASKPASS",
        "LANGUAGE",
        "GIT_DIR",
        "GIT_WORK_TREE",
    ] {
        restore.env.push((BStr::new(var), Platform::get_env(var)));
    }
    Platform::clear_env("GIT_CONFIG_COUNT").unwrap();

    let dir = get_unique_tmp_directory();
    let marker = dir.path().join("marker");
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join("file"), "a").unwrap();
    let execute = |command: &[BString]| {
        let mut output = BString::default();
        process
            .execute(command, &mut output, Some(repo.as_path()))
            .unwrap()
    };
    assert_eq!(0, execute(&["git".into(), "init".into(), "-q".into()]));
    assert_eq!(0, execute(&["git".into(), "add".into(), "file".into()]));
    assert_eq!(
        0,
        execute(&[
            "git".into(),
            "config".into(),
            "core.fsmonitor".into(),
            bformat!("touch {marker}"),
        ])
    );

    Git::clean_env(&process).unwrap();
    Git::clean_env(&process).unwrap();
    assert_eq!(
        Some(BString::from("1")),
        Platform::get_env("GIT_CONFIG_COUNT")
    );
    assert_eq!(
        0,
        execute(&["git".into(), "status".into(), "--porcelain".into()])
    );
    assert!(!marker.exists());
}

fn rand_hex() -> BString {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    display_to_bytes(format_args!("{:016x}", nanos as u64))
}
