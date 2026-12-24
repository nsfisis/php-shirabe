//! ref: composer/src/Composer/Util/Url.php sha1:8461c8c036acb5aeb84d5d01cb336eee595613f9

use crate::config::Config;
use crate::util::GitHub;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, ToPhpString as _, TypeError, bformat, get_debug_type,
    in_array_strict, parse_url, php_regex, php_str, preg_is_match, preg_match, preg_replace,
    preg_replace_callback, strlen, strpos, strtolower, substr,
};

pub struct Url;

impl Url {
    /// Well-known credential markers used in the user or password slot of URLs by various services
    /// (e.g. Bitbucket's x-token-auth or GitLab's gitlab-ci-token). These are not secret and are
    /// therefore safe to display verbatim rather than obfuscating them.
    pub const NON_SECRET_CREDENTIALS: &'static [&'static BStr] = &[
        php_str(b"private-token"),
        php_str(b"x-token-auth"),
        php_str(b"oauth2"),
        php_str(b"gitlab-ci-token"),
        php_str(b"x-oauth-basic"),
    ];

    pub fn update_dist_reference(
        config: &Config,
        url: impl AsRef<[u8]>,
        r#ref: impl AsRef<[u8]>,
    ) -> anyhow::Result<BString> {
        let mut url = BString::from(url.as_ref());
        let r#ref = r#ref.as_ref();
        let host = parse_url(&url)
            .and_then(|parsed| parsed.host)
            .unwrap_or_default();

        if host == "api.github.com" || host == "github.com" || host == "www.github.com" {
            if let Some(m) = preg_match(
                php_regex!(
                    r"{^https?://(?:www\.)?github\.com/([^/]+)/([^/]+)/(zip|tar)ball/(.+)$}i"
                ),
                &url,
            ) {
                url = bformat!(
                    "https://api.github.com/repos/{}/{}/{}ball/{}",
                    m.get(1).unwrap_or_default(),
                    m.get(2).unwrap_or_default(),
                    m.get(3).unwrap_or_default(),
                    r#ref
                );
            } else if let Some(m) = preg_match(
                php_regex!(
                    r"{^https?://(?:www\.)?github\.com/([^/]+)/([^/]+)/archive/.+\.(zip|tar)(?:\.gz)?$}i"
                ),
                &url,
            ) {
                url = bformat!(
                    "https://api.github.com/repos/{}/{}/{}ball/{}",
                    m.get(1).unwrap_or_default(),
                    m.get(2).unwrap_or_default(),
                    m.get(3).unwrap_or_default(),
                    r#ref
                );
            } else if let Some(m) = preg_match(
                php_regex!(
                    r"{^https?://api\.github\.com/repos/([^/]+)/([^/]+)/(zip|tar)ball(?:/.+)?$}i"
                ),
                &url,
            ) {
                url = bformat!(
                    "https://api.github.com/repos/{}/{}/{}ball/{}",
                    m.get(1).unwrap_or_default(),
                    m.get(2).unwrap_or_default(),
                    m.get(3).unwrap_or_default(),
                    r#ref
                );
            }
        } else if host == "bitbucket.org" || host == "www.bitbucket.org" {
            if let Some(m) = preg_match(
                php_regex!(
                    r"{^https?://(?:www\.)?bitbucket\.org/([^/]+)/([^/]+)/get/(.+)\.(zip|tar\.gz|tar\.bz2)$}i"
                ),
                &url,
            ) {
                url = bformat!(
                    "https://bitbucket.org/{}/{}/get/{}.{}",
                    m.get(1).unwrap_or_default(),
                    m.get(2).unwrap_or_default(),
                    r#ref,
                    m.get(4).unwrap_or_default()
                );
            }
        } else if host == "gitlab.com" || host == "www.gitlab.com" {
            if let Some(m) = preg_match(
                php_regex!(
                    r"{^https?://(?:www\.)?gitlab\.com/api/v[34]/projects/([^/]+)/repository/archive\.(zip|tar\.gz|tar\.bz2|tar)\?sha=.+$}i"
                ),
                &url,
            ) {
                url = bformat!(
                    "https://gitlab.com/api/v4/projects/{}/repository/archive.{}?sha={}",
                    m.get(1).unwrap_or_default(),
                    m.get(2).unwrap_or_default(),
                    r#ref
                );
            }
        } else if in_array_strict(
            PhpMixed::string(host.clone()),
            config.get_list("github-domains")?.iter(),
        ) {
            url = preg_replace(
                php_regex!(r"{(/repos/[^/]+/[^/]+/(zip|tar)ball)(?:/.+)?$}i"),
                bformat!("$1/{}", r#ref),
                &url,
            );
        } else if in_array_strict(
            PhpMixed::string(host),
            config.get_list("gitlab-domains")?.iter(),
        ) {
            url = preg_replace(
                php_regex!(
                    r"{(/api/v[34]/projects/[^/]+/repository/archive\.(?:zip|tar\.gz|tar\.bz2|tar)\?sha=).+$}i"
                ),
                bformat!("${{1}}{}", r#ref),
                &url,
            );
        }

        assert!(!url.is_empty());

        Ok(url)
    }

    pub fn get_origin(config: &Config, url: impl AsRef<[u8]>) -> anyhow::Result<BString> {
        let url = url.as_ref();
        if url.starts_with(b"file://") {
            return Ok(url.into());
        }

        let parsed = parse_url(url);
        let mut origin = parsed
            .as_ref()
            .and_then(|parsed| parsed.host.clone())
            .unwrap_or_default();
        if let Some(port) = parsed
            .and_then(|parsed| parsed.port)
            .filter(|port| *port != 0)
        {
            origin = bformat!("{origin}:{port}");
        }

        if origin.ends_with(b".github.com") && origin != "codeload.github.com" {
            return Ok("github.com".into());
        }

        if origin == "repo.packagist.org" {
            return Ok("packagist.org".into());
        }

        if origin.is_empty() {
            origin = url.into();
        }

        // Gitlab can be installed in a non-root context (i.e. gitlab.com/foo). When downloading archives the originUrl
        // is the host without the path, so we look for the registered gitlab-domains matching the host here
        if !origin.contains(&b'/')
            && !in_array_strict(
                PhpMixed::string(origin.clone()),
                config.get_list("gitlab-domains")?.iter(),
            )
        {
            for gitlab_domain in config.get_list("gitlab-domains")? {
                let subject = match &gitlab_domain {
                    PhpMixed::List(_) | PhpMixed::Array(_) => {
                        return Err(InvalidArgumentException::new(
                            "$subject as an array is not supported. You can use 'foreach' instead.",
                        )
                        .into());
                    }
                    PhpMixed::Null => {
                        return Err(TypeError::new("$subject must be a string, NULL given.").into());
                    }
                    PhpMixed::Object(_) => {
                        return Err(
                            TypeError::new("$subject must be a string, object given.").into()
                        );
                    }
                    scalar => scalar.to_php_string(),
                };
                // configured domains may spell out a port the URL omits, see GitLab::authorize_oauth
                let bc_domain = preg_replace(php_regex!(r"{^([^/]+):\d+}"), "$1", &subject);
                if !subject.is_empty()
                    && (bc_domain == origin || bc_domain.starts_with(&bformat!("{origin}/")))
                {
                    let PhpMixed::String(gitlab_domain) = gitlab_domain else {
                        return Err(TypeError::new(bformat!("Composer\\Util\\Url::getOrigin(): Return value must be of type string, {} returned", get_debug_type(&gitlab_domain)))
                        .into());
                    };
                    return Ok(gitlab_domain);
                }
            }
        }

        Ok(origin)
    }

    /// Whether a redirect to the given URL may be followed. Composer only follows
    /// redirects to http(s) targets, never to other stream wrappers (file://, etc.).
    pub fn is_allowed_redirect(url: impl AsRef<[u8]>) -> bool {
        let scheme = parse_url(url).and_then(|parsed| parsed.scheme);

        scheme.is_some_and(|scheme| ["http", "https"].iter().any(|s| strtolower(&scheme) == *s))
    }

    pub fn sanitize(url: impl AsRef<[u8]>) -> BString {
        // GitHub repository rename result in redirect locations containing the access_token as GET parameter
        // e.g. https://api.github.com/repositories/9999999999?access_token=github_token
        let url = preg_replace(php_regex!(r"{([&?]access_token=)[^&]+}"), "$1***", url);

        if strpos(&url, "@").is_none() {
            return url;
        }

        // matches every scheme://user:pass@ in the string as URLs are usually embedded in a longer
        // message, plus a scheme-less one at the very start for URLs passed in on their own
        preg_replace_callback(
            php_regex!(
                r"{(?:(?P<prefix>[a-z0-9][a-z0-9+.-]*://)|\A)(?P<user>[^:/\s?#]*)(?::(?P<password>[^\s/?#]*))?@}i"
            ),
            |m| {
                let user = Self::sanitize_username(m.name("user").unwrap_or_default());
                let prefix = m.name("prefix").unwrap_or_default();
                if !m.name("password").unwrap_or_default().is_empty() {
                    return Ok(bformat!("{prefix}{user}:***@"));
                }

                Ok(bformat!("{prefix}{user}@"))
            },
            &url,
        )
        .expect("the replacement callback cannot fail")
    }

    /// Removes the credentials from a URL entirely, for URLs which get persisted somewhere (e.g. in a git remote)
    ///
    /// Unlike sanitize() this also drops the username, as a bare token in the user slot is a credential too.
    pub fn strip_credentials(url: impl AsRef<[u8]>) -> BString {
        preg_replace_callback(
            php_regex!(
                r"{(?P<prefix>[a-z0-9][a-z0-9+.-]*://)(?P<user>[^:/\s?#]*)(?::(?P<password>[^\s/?#]*))?@}i"
            ),
            |m| {
                let prefix = m.name("prefix").unwrap_or_default();
                if m.name("password").unwrap_or_default().is_empty()
                    && !preg_is_match(php_regex!("{^https?://$}i"), prefix)
                {
                    return Ok(bformat!("{prefix}{}@", m.name("user").unwrap_or_default()));
                }

                Ok(BString::from(prefix))
            },
            url.as_ref(),
        )
        .expect("the replacement callback cannot fail")
    }

    /// Returns a display-safe version of the user/token part of a URL's userinfo.
    ///
    /// Modern GitHub tokens (e.g. ghp_xxx, github_pat_xxx) and any other long (12char+) value keep
    /// only their first 3 chars (enough to tell which token is in use); short values (typical
    /// account names) and well-known non-secret markers are returned unchanged.
    pub fn sanitize_username(user: impl AsRef<[u8]>) -> BString {
        let user = user.as_ref();
        // well-known non-secret credential markers (e.g. Bitbucket's x-token-auth) are safe to show verbatim
        if Self::NON_SECRET_CREDENTIALS.contains(&user.as_bstr()) {
            return user.into();
        }
        // GitHub tokens and any other long (12char+) value keep only their first 3 chars
        if preg_is_match(GitHub::GITHUB_TOKEN_REGEX, user) || strlen(user) >= 12 {
            return bformat!("{}***", substr(user, 0, Some(3)));
        }

        user.into()
    }
}
