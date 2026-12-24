//! ref: composer/tests/Composer/Test/Util/UrlTest.php sha1:aa00c586a0199398aed4451b3eb88a5e1943df08

use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::util::Url;
use shirabe_php_shim::{PhpMixed, ToPhpString};

fn conf(entries: &[(&BStr, &[&BStr])]) -> IndexMap<BString, PhpMixed> {
    entries
        .iter()
        .map(|(k, vals)| {
            (
                k.to_php_string(),
                PhpMixed::List(
                    vals.iter()
                        .map(|v| PhpMixed::string(v.to_php_string()))
                        .collect(),
                ),
            )
        })
        .collect()
}

#[test]
fn test_update_dist_reference() {
    for (url, expected_url, c, r#ref) in dist_refs_provider() {
        let config = Config::new(true, None);
        let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
        merged.insert("config".into(), PhpMixed::Array(c));
        config.merge(&merged, Config::SOURCE_UNKNOWN);

        assert_eq!(
            expected_url,
            Url::update_dist_reference(&config, url, r#ref).unwrap()
        );
    }
}

fn dist_refs_provider() -> Vec<(
    &'static BStr,
    &'static BStr,
    IndexMap<BString, PhpMixed>,
    &'static BStr,
)> {
    vec![
        // github
        (
            BStr::new("https://github.com/foo/bar/zipball/abcd"),
            BStr::new("https://api.github.com/repos/foo/bar/zipball/newref"),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new("https://www.github.com/foo/bar/zipball/abcd"),
            BStr::new("https://api.github.com/repos/foo/bar/zipball/newref"),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new("https://github.com/foo/bar/archive/abcd.zip"),
            BStr::new("https://api.github.com/repos/foo/bar/zipball/newref"),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new("https://github.com/foo/bar/archive/abcd.tar.gz"),
            BStr::new("https://api.github.com/repos/foo/bar/tarball/newref"),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new("https://api.github.com/repos/foo/bar/tarball"),
            BStr::new("https://api.github.com/repos/foo/bar/tarball/newref"),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new("https://api.github.com/repos/foo/bar/tarball/abcd"),
            BStr::new("https://api.github.com/repos/foo/bar/tarball/newref"),
            conf(&[]),
            BStr::new("newref"),
        ),
        // github enterprise
        (
            BStr::new("https://mygithub.com/api/v3/repos/foo/bar/tarball/abcd"),
            BStr::new("https://mygithub.com/api/v3/repos/foo/bar/tarball/newref"),
            conf(&[(BStr::new("github-domains"), &[BStr::new("mygithub.com")])]),
            BStr::new("newref"),
        ),
        // bitbucket
        (
            BStr::new("https://bitbucket.org/foo/bar/get/abcd.zip"),
            BStr::new("https://bitbucket.org/foo/bar/get/newref.zip"),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new("https://www.bitbucket.org/foo/bar/get/abcd.tar.bz2"),
            BStr::new("https://bitbucket.org/foo/bar/get/newref.tar.bz2"),
            conf(&[]),
            BStr::new("newref"),
        ),
        // gitlab
        (
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=abcd",
            ),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=newref",
            ),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new(
                "https://www.gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=abcd",
            ),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha=newref",
            ),
            conf(&[]),
            BStr::new("newref"),
        ),
        (
            BStr::new(
                "https://gitlab.com/api/v3/projects/foo%2Fbar/repository/archive.tar.gz?sha=abcd",
            ),
            BStr::new(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.tar.gz?sha=newref",
            ),
            conf(&[]),
            BStr::new("newref"),
        ),
        // gitlab enterprise
        (
            BStr::new(
                "https://mygitlab.com/api/v4/projects/foo%2Fbar/repository/archive.tar.gz?sha=abcd",
            ),
            BStr::new(
                "https://mygitlab.com/api/v4/projects/foo%2Fbar/repository/archive.tar.gz?sha=newref",
            ),
            conf(&[(BStr::new("gitlab-domains"), &[BStr::new("mygitlab.com")])]),
            BStr::new("newref"),
        ),
        (
            BStr::new(
                "https://mygitlab.com/api/v3/projects/foo%2Fbar/repository/archive.tar.bz2?sha=abcd",
            ),
            BStr::new(
                "https://mygitlab.com/api/v3/projects/foo%2Fbar/repository/archive.tar.bz2?sha=newref",
            ),
            conf(&[(BStr::new("gitlab-domains"), &[BStr::new("mygitlab.com")])]),
            BStr::new("newref"),
        ),
        (
            BStr::new(
                "https://mygitlab.com/api/v3/projects/foo%2Fbar/repository/archive.tar.bz2?sha=abcd",
            ),
            BStr::new(
                "https://mygitlab.com/api/v3/projects/foo%2Fbar/repository/archive.tar.bz2?sha=65",
            ),
            conf(&[(BStr::new("gitlab-domains"), &[BStr::new("mygitlab.com")])]),
            BStr::new("65"),
        ),
    ]
}

#[test]
fn test_get_origin() {
    for (expected, url, gitlab_domain) in get_origin_provider() {
        let config = Config::new(false, None);
        let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
        merged.insert(
            "config".into(),
            PhpMixed::Array(conf(&[(BStr::new("gitlab-domains"), &[gitlab_domain])])),
        );
        config.merge(&merged, "test");

        assert_eq!(expected, Url::get_origin(&config, url).unwrap());
    }
}

/// The last element is the only domain merged on top of the default gitlab.com.
fn get_origin_provider() -> Vec<(&'static BStr, &'static BStr, &'static BStr)> {
    vec![
        // a host that is only a shorter prefix of a configured domain must not resolve to it
        (
            BStr::new("gitlab.example.co"),
            BStr::new("https://gitlab.example.co/foo/bar/repository/archive.zip"),
            BStr::new("gitlab.example.com"),
        ),
        (
            BStr::new("gitlab.example.co"),
            BStr::new("https://gitlab.example.co/foo/bar/repository/archive.zip"),
            BStr::new("gitlab.example.co.uk/gitlab"),
        ),
        (
            BStr::new("gitlab.example.com"),
            BStr::new("https://gitlab.example.com/foo/bar/repository/archive.zip"),
            BStr::new("gitlab.example.com"),
        ),
        (
            BStr::new("gitlab.example.com/gitlab"),
            BStr::new("https://gitlab.example.com/foo/bar/repository/archive.zip"),
            BStr::new("gitlab.example.com/gitlab"),
        ),
        // a configured domain may spell out a port the URL omits
        (
            BStr::new("gitlab.example.com:443"),
            BStr::new("https://gitlab.example.com/foo/bar/repository/archive.zip"),
            BStr::new("gitlab.example.com:443"),
        ),
        (
            BStr::new("gitlab.example.com:443/gitlab"),
            BStr::new("https://gitlab.example.com/foo/bar/repository/archive.zip"),
            BStr::new("gitlab.example.com:443/gitlab"),
        ),
    ]
}

#[test]
fn test_sanitize() {
    for (expected, url) in sanitize_provider() {
        assert_eq!(expected, Url::sanitize(url));
    }
}

#[test]
fn test_sanitize_is_idempotent() {
    for (expected, url) in sanitize_provider() {
        assert_eq!(expected, Url::sanitize(Url::sanitize(url)));
    }
}

#[test]
fn test_is_allowed_redirect() {
    for (expected, url) in is_allowed_redirect_provider() {
        assert_eq!(expected, Url::is_allowed_redirect(url), "{url:?}");
    }
}

fn is_allowed_redirect_provider() -> Vec<(bool, &'static BStr)> {
    vec![
        (true, BStr::new("http://example.org/foo")),
        (true, BStr::new("https://example.org/foo")),
        (true, BStr::new("HTTPS://example.org/foo")),
        (false, BStr::new("file://localhost/etc/passwd")),
        (false, BStr::new("file:///etc/passwd")),
        (false, BStr::new("phar://archive.phar/file")),
        (false, BStr::new("data://text/plain;base64,Zm9v")),
        (false, BStr::new("ftp://example.org/foo")),
        (false, BStr::new("/foo/bar")),
        (false, BStr::new("example.org/foo")),
    ]
}

fn sanitize_provider() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        // empty input safe (callers may pass `$x ?? ''` for nullable URLs)
        (BStr::new(""), BStr::new("")),
        // with scheme
        (
            BStr::new("https://foo:***@example.org/"),
            BStr::new("https://foo:bar@example.org/"),
        ),
        (
            BStr::new("https://foo@example.org/"),
            BStr::new("https://foo@example.org/"),
        ),
        (
            BStr::new("https://example.org/"),
            BStr::new("https://example.org/"),
        ),
        (
            BStr::new("http://10a***:***@example.org"),
            BStr::new("http://10a8f08e8d7b7b9:foo@example.org"),
        ),
        (
            BStr::new("https://foo:***@example.org:123/"),
            BStr::new("https://foo:bar@example.org:123/"),
        ),
        (
            BStr::new("https://example.org/foo/bar?access_token=***"),
            BStr::new("https://example.org/foo/bar?access_token=abcdef"),
        ),
        (
            BStr::new("https://example.org/foo/bar?foo=bar&access_token=***"),
            BStr::new("https://example.org/foo/bar?foo=bar&access_token=abcdef"),
        ),
        (
            BStr::new("https://ghp***:***@github.com/acme/repo"),
            BStr::new(
                "https://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB:x-oauth-basic@github.com/acme/repo",
            ),
        ),
        (
            BStr::new("https://git***:***@github.com/acme/repo"),
            BStr::new(
                "https://github_pat_1234567890abcdefghijkl_1234567890abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVW:x-oauth-basic@github.com/acme/repo",
            ),
        ),
        (
            BStr::new("http://abc***:***@example.org:123/"),
            BStr::new("http://abcdefghijkl:bar@example.org:123/"),
        ),
        (
            BStr::new("https://abc***:***@example.org:123/"),
            BStr::new("https://abcdefghijklmnop:bar@example.org:123/"),
        ),
        // token/long username in the user slot without a password (e.g. https://TOKEN@host)
        (
            BStr::new("https://ghp***@github.com/acme/repo"),
            BStr::new("https://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB@github.com/acme/repo"),
        ),
        (
            BStr::new("https://git***@github.com/acme/repo"),
            BStr::new(
                "https://github_pat_1234567890abcdefghijkl_1234567890abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVW@github.com/acme/repo",
            ),
        ),
        (
            BStr::new("http://10a***@example.org"),
            BStr::new("http://10a8f08e8d7b7b9@example.org"),
        ),
        (
            BStr::new("https://abc***@example.org:123/"),
            BStr::new("https://abcdefghijklmnop@example.org:123/"),
        ),
        // well-known non-secret credential markers are shown verbatim even though they are 12char+
        (
            BStr::new("https://x-token-auth:***@bitbucket.org/acme/repo"),
            BStr::new("https://x-token-auth:secret@bitbucket.org/acme/repo"),
        ),
        (
            BStr::new("https://gitlab-ci-token:***@gitlab.example.org/"),
            BStr::new("https://gitlab-ci-token:realtoken@gitlab.example.org/"),
        ),
        // without scheme
        (
            BStr::new("foo:***@example.org/"),
            BStr::new("foo:bar@example.org/"),
        ),
        (BStr::new("foo@example.org/"), BStr::new("foo@example.org/")),
        (BStr::new("example.org/"), BStr::new("example.org/")),
        (
            BStr::new("10a***:***@example.org"),
            BStr::new("10a8f08e8d7b7b9:foo@example.org"),
        ),
        (
            BStr::new("foo:***@example.org:123/"),
            BStr::new("foo:bar@example.org:123/"),
        ),
        (
            BStr::new("example.org/foo/bar?access_token=***"),
            BStr::new("example.org/foo/bar?access_token=abcdef"),
        ),
        (
            BStr::new("example.org/foo/bar?foo=bar&access_token=***"),
            BStr::new("example.org/foo/bar?foo=bar&access_token=abcdef"),
        ),
        (
            BStr::new("abc***:***@example.org:123/"),
            BStr::new("abcdefghijkl:bar@example.org:123/"),
        ),
        (
            BStr::new("abc***:***@example.org:123/"),
            BStr::new("abcdefghijklmnop:bar@example.org:123/"),
        ),
        (
            BStr::new("ghp***@github.com/acme/repo"),
            BStr::new("ghp_1234567890abcdefghijklmnopqrstuvwxyzAB@github.com/acme/repo"),
        ),
        (
            BStr::new("10a***@example.org"),
            BStr::new("10a8f08e8d7b7b9@example.org"),
        ),
        (
            BStr::new("abc***@example.org:123/"),
            BStr::new("abcdefghijklmnop@example.org:123/"),
        ),
        // anywhere in the string, as URLs usually reach sanitize() embedded in a longer message
        (
            BStr::new(
                "Failed to execute git clone --mirror -- https://foo:***@example.org/private/repo.git /cache/repo",
            ),
            BStr::new(
                "Failed to execute git clone --mirror -- https://foo:bar@example.org/private/repo.git /cache/repo",
            ),
        ),
        (
            BStr::new("tried https://foo:***@example.org/a and https://baz:***@example.com/b"),
            BStr::new("tried https://foo:bar@example.org/a and https://baz:qux@example.com/b"),
        ),
        (
            BStr::new("fatal: unable to access 'https://gitlab-ci-token:***@example.org/g/r.git/'"),
            BStr::new(
                "fatal: unable to access 'https://gitlab-ci-token:realtoken@example.org/g/r.git/'",
            ),
        ),
        // passwords/usernames containing @ are masked up to the last @ of the authority
        (
            BStr::new("https://foo:***@example.org/repo.git"),
            BStr::new("https://foo:bar@baz@example.org/repo.git"),
        ),
        (
            BStr::new("https://use***:***@example.org/repo.git"),
            BStr::new("https://user@corp.example:realtoken@example.org/repo.git"),
        ),
        // empty user slot, e.g. https://:TOKEN@host
        (
            BStr::new("https://:***@example.org/"),
            BStr::new("https://:realtoken@example.org/"),
        ),
        // empty password slot, e.g. https://TOKEN:@host
        (
            BStr::new("https://ghp***@github.com/acme/repo"),
            BStr::new("https://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB:@github.com/acme/repo"),
        ),
        // schemes containing + . -
        (
            BStr::new("git+ssh://foo:***@example.org/repo.git"),
            BStr::new("git+ssh://foo:bar@example.org/repo.git"),
        ),
        (
            BStr::new("svn+ssh://foo:***@example.org/repo"),
            BStr::new("svn+ssh://foo:bar@example.org/repo"),
        ),
        // @ without credentials in front of it is left alone
        (
            BStr::new(
                "fatal: unable to access 'https://example.org/private/repo.git/': Could not resolve host",
            ),
            BStr::new(
                "fatal: unable to access 'https://example.org/private/repo.git/': Could not resolve host",
            ),
        ),
        (
            BStr::new("https://example.org/foo/bar@2x.png"),
            BStr::new("https://example.org/foo/bar@2x.png"),
        ),
    ]
}

#[test]
fn test_strip_credentials() {
    for (expected, url) in strip_credentials_provider() {
        assert_eq!(expected, Url::strip_credentials(url));
    }
}

fn strip_credentials_provider() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("https://example.org/repo.git"),
            BStr::new("https://user:pass@example.org/repo.git"),
        ),
        // a bare token in the user slot is a credential too, and has no colon to key off
        (
            BStr::new("https://github.com/acme/repo.git"),
            BStr::new(
                "https://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB@github.com/acme/repo.git",
            ),
        ),
        (
            BStr::new("https://example.org/repo.git"),
            BStr::new("https://user:pa@ss@example.org/repo.git"),
        ),
        (
            BStr::new("https://example.org:8080/repo.git"),
            BStr::new("https://user:pass@example.org:8080/repo.git"),
        ),
        (
            BStr::new("https://example.org/repo.git?ref=a@b"),
            BStr::new("https://user:pass@example.org/repo.git?ref=a@b"),
        ),
        // token in the user slot with an empty password, as Git::run_commands() builds for token-only http-basic auth
        (
            BStr::new("https://github.com/acme/repo.git"),
            BStr::new(
                "https://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB:@github.com/acme/repo.git",
            ),
        ),
        (
            BStr::new("https://example.org/repo.git"),
            BStr::new("https://:@example.org/repo.git"),
        ),
        // nothing to strip
        (
            BStr::new("https://example.org/repo.git"),
            BStr::new("https://example.org/repo.git"),
        ),
        (
            BStr::new("https://example.org/@scope/repo.git"),
            BStr::new("https://example.org/@scope/repo.git"),
        ),
        (
            BStr::new("git@example.org:acme/repo.git"),
            BStr::new("git@example.org:acme/repo.git"),
        ),
        // ssh login name is not a credential and must be preserved
        (
            BStr::new("ssh://git@example.org/repo.git"),
            BStr::new("ssh://git@example.org/repo.git"),
        ),
        (
            BStr::new("ssh://gogs@git.int.example/group/pkg.git"),
            BStr::new("ssh://gogs@git.int.example/group/pkg.git"),
        ),
        (
            BStr::new("ssh://git.int.example/group/pkg.git"),
            BStr::new("ssh://gogs:secret@git.int.example/group/pkg.git"),
        ),
        (
            BStr::new("ssh://gogs@git.int.example/group/pkg.git"),
            BStr::new("ssh://gogs:@git.int.example/group/pkg.git"),
        ),
        (
            BStr::new("git+ssh://gogs@git.int.example/group/pkg.git"),
            BStr::new("git+ssh://gogs@git.int.example/group/pkg.git"),
        ),
        (
            BStr::new("git+ssh://git.int.example/group/pkg.git"),
            BStr::new("git+ssh://gogs:secret@git.int.example/group/pkg.git"),
        ),
    ]
}
