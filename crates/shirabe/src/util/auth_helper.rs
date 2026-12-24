//! ref: composer/src/Composer/Util/AuthHelper.php sha1:0df619235bc6d64136e6e87dc2e8dd795b93590e

use crate::config::Config;
use crate::downloader::TransportException;
use crate::io::{IOInterface, IOInterfaceWrite, io_interface};
use crate::util::{Bitbucket, GitHub, GitLab, HttpOptions, StreamContextOptions, Url};
use bstr::{B, BStr, BString, ByteSlice as _, ByteVec as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    E_USER_DEPRECATED, PhpMixed, RuntimeException, ToPhpString, TypeError, array_merge,
    base64_encode, bformat, bwrite, explode, get_debug_type, in_array_loose, in_array_strict,
    is_array, is_string, json_decode_assoc, parse_url, php_regex, preg_is_match, str_replace,
    strpos, strtolower, substr, trigger_error, trim,
};
use shirabe_symfony_console::input::InputValue;

#[derive(Debug)]
pub struct AuthHelper {
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    displayed_origin_authentications: IndexMap<BString, BString>,
    bitbucket_retry: IndexMap<BString, bool>,
}

#[derive(Debug)]
pub struct PromptAuthResult {
    pub retry: bool,
    pub store_auth: StoreAuth,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StoreAuth {
    Bool(bool),
    Prompt,
}

impl AuthHelper {
    pub fn new(io: std::rc::Rc<dyn IOInterface>, config: std::rc::Rc<Config>) -> Self {
        Self {
            io,
            config,
            displayed_origin_authentications: IndexMap::new(),
            bitbucket_retry: IndexMap::new(),
        }
    }

    pub fn store_auth(&self, origin: &BStr, store_auth: StoreAuth) -> anyhow::Result<()> {
        let mut store: Option<()> = None;
        let config = &self.config;
        let config_source = config.get_auth_config_source();
        if matches!(store_auth, StoreAuth::Bool(true)) {
            store = Some(());
        } else if matches!(store_auth, StoreAuth::Prompt) {
            let answer = self.io.ask_and_validate(
                bformat!(
                    "Do you want to store credentials for {origin} in {} ? [Yn] ",
                    config_source.get_name()?
                ),
                Box::new(|value: InputValue| -> anyhow::Result<InputValue> {
                    let input = strtolower(substr(
                        trim(value.as_string().unwrap_or_default()),
                        0,
                        Some(1),
                    ));
                    if in_array_loose(
                        input.clone(),
                        &[
                            PhpMixed::string(BString::from("y")),
                            PhpMixed::string(BString::from("n")),
                        ],
                    ) {
                        return Ok(InputValue::String(input));
                    }
                    Err(RuntimeException::new(BString::from("Please answer (y)es or (n)o")).into())
                }),
                None,
                InputValue::from("y"),
            )?;

            if answer.as_string() == Some("y".into()) {
                store = Some(());
            }
        }
        if store.is_some() {
            config_source.add_config_setting(
                bstr::BStr::new(&bformat!("http-basic.{origin}")),
                PhpMixed::Array(
                    self.io
                        .get_authentication(origin)
                        .into_iter()
                        .map(|(k, v)| (k, v.map_or(PhpMixed::Null, PhpMixed::string)))
                        .collect(),
                ),
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    pub fn prompt_auth_if_needed(
        &mut self,
        url: &BStr,
        origin: &BStr,
        status_code: i64,
        reason: Option<&BStr>,
        headers: Vec<BString>,
        retry_count: i64,
        response_body: Option<&BStr>,
    ) -> anyhow::Result<PromptAuthResult> {
        let mut store_auth: StoreAuth = StoreAuth::Bool(false);

        if in_array_strict(
            PhpMixed::string(origin),
            &self.config.get_list("github-domains")?,
        ) {
            // if two or more requests are started together for the same GitHub origin, the first one
            // will prompt for and store a token; the others should retry with that token before
            // prompting again, so the user is not asked for the same token multiple times
            // see https://github.com/composer/composer/issues/12905
            if self.io.has_authentication(origin) && retry_count == 0 {
                return Ok(PromptAuthResult {
                    retry: true,
                    store_auth: StoreAuth::Bool(false),
                });
            }
            let mut git_hub_util = GitHub::new(self.io.clone(), self.config.clone(), None, None)?;
            let mut message = BString::from("\n");

            let rate_limited = git_hub_util.is_rate_limited(&headers);
            let requires_sso = git_hub_util.requires_sso(&headers);

            if requires_sso {
                let sso_url = git_hub_util.get_sso_url(&headers);
                message = bformat!(
                    "GitHub API token requires SSO authorization. Authorize this token at {}\n",
                    Url::sanitize(sso_url.unwrap_or_default())
                );
                self.io.write_error(&message);
                if !self.io.is_interactive() {
                    return Err(TransportException::new(
                        bformat!("Could not authenticate against {origin}"),
                        403,
                    )
                    .into());
                }
                self.io.ask(
                    "After authorizing your token, confirm that you would like to retry the request",
                    InputValue::Null,
                )?;

                return Ok(PromptAuthResult {
                    retry: true,
                    store_auth,
                });
            }

            if rate_limited {
                let rate_limit = git_hub_util.get_rate_limit(&headers);
                if self.io.has_authentication(origin) {
                    message = BString::from(
                        "Review your configured GitHub OAuth token or enter a new one to go over the API rate limit.",
                    );
                } else {
                    message =
                        BString::from("Create a GitHub OAuth token to go over the API rate limit.");
                }

                message = bformat!(
                    "GitHub API limit ({} calls/hr) is exhausted, could not fetch {}. {message} You can also wait until {} for the rate limit to reset.\n",
                    Url::sanitize(url),
                    rate_limit
                        .get(B("limit"))
                        .map(ToPhpString::to_php_string)
                        .unwrap_or_default(),
                    rate_limit
                        .get(B("reset"))
                        .map(ToPhpString::to_php_string)
                        .unwrap_or_default()
                );
            } else {
                // Try to extract a more specific error message from GitHub's API response
                let mut git_hub_api_message: Option<BString> = None;
                if let Some(body) = response_body {
                    let decoded = json_decode_assoc(body)?;
                    if is_array(&decoded)
                        && let Some(arr) = decoded.as_array()
                        && let Some(msg) = arr.get(B("message"))
                        && is_string(msg)
                    {
                        git_hub_api_message = msg.as_string().map(BString::from);
                    }
                }

                if let Some(api_message) = git_hub_api_message {
                    bwrite!(
                        message,
                        "Could not fetch {}: {api_message}",
                        Url::sanitize(url)
                    );
                } else {
                    bwrite!(message, "Could not fetch {}, please ", Url::sanitize(url));
                    if self.io.has_authentication(origin) {
                        message.push_str(
                            "review your configured GitHub OAuth token or enter a new one to access private repos",
                        );
                    } else {
                        message.push_str("create a GitHub OAuth token to access private repos");
                    }
                }
            }

            if !git_hub_util.authorize_oauth(origin)?
                && (!self.io.is_interactive()
                    || !git_hub_util
                        .authorize_oauth_interactively(origin, Some(BStr::new(&message)))?)
            {
                return Err(TransportException::new(
                    bformat!("Could not authenticate against {origin}"),
                    401,
                )
                .into());
            }
        } else if in_array_strict(
            PhpMixed::string(origin),
            &self.config.get_list("gitlab-domains")?,
        ) {
            let message = bformat!(
                "\nCould not fetch {}, enter your {origin} credentials {}",
                Url::sanitize(url),
                if status_code == 401 {
                    "to access private repos"
                } else {
                    "to go over the API rate limit"
                }
            );
            let mut git_lab_util = GitLab::new(self.io.clone(), self.config.clone(), None, None)?;

            let mut auth: Option<IndexMap<BString, Option<BString>>> = None;
            if self.io.has_authentication(origin) {
                auth = Some(self.io.get_authentication(origin));
                let password = auth
                    .as_ref()
                    .and_then(|a| a.get(bstr::B("password")))
                    .and_then(|v| v.clone())
                    .unwrap_or_default();
                if matches!(
                    password.as_slice(),
                    b"gitlab-ci-token" | b"private-token" | b"oauth2"
                ) || auth
                    .as_ref()
                    .and_then(|a| a.get(bstr::B("username")))
                    .and_then(|v| v.as_ref())
                    .is_some_and(|username| username == "gitlab-ci-token")
                {
                    return Err(TransportException::new(
                        bformat!(
                            "Invalid credentials for '{}', aborting.",
                            Url::sanitize(url)
                        ),
                        status_code,
                    )
                    .into());
                }
            }

            let scheme = parse_url(url).and_then(|parsed| parsed.scheme);
            if !git_lab_util.authorize_oauth(origin)?
                && (!self.io.is_interactive()
                    || !git_lab_util.authorize_oauth_interactively(
                        scheme.unwrap_or_default().as_bstr(),
                        origin,
                        Some(BStr::new(&message)),
                    )?)
            {
                return Err(TransportException::new(
                    bformat!("Could not authenticate against {origin}"),
                    401,
                )
                .into());
            }

            if let Some(prev_auth) = auth
                && self.io.has_authentication(origin)
            {
                let current_auth = self.io.get_authentication(origin);
                if prev_auth == current_auth {
                    return Err(TransportException::new(
                        bformat!(
                            "Invalid credentials for '{}', aborting.",
                            Url::sanitize(url)
                        ),
                        status_code,
                    )
                    .into());
                }
            }
        } else if origin == "bitbucket.org" || origin == "api.bitbucket.org" {
            let mut ask_for_oauth_token = true;
            let origin = B("bitbucket.org").as_bstr();
            if self.io.has_authentication(origin) {
                let auth = self.io.get_authentication(origin);
                let username = auth
                    .get(bstr::B("username"))
                    .and_then(|v| v.clone())
                    .unwrap_or_default();
                if username != "x-token-auth" {
                    let mut bitbucket_util =
                        Bitbucket::new(self.io.clone(), self.config.clone(), None, None, None)?;
                    let password = auth
                        .get(bstr::B("password"))
                        .and_then(|v| v.clone())
                        .unwrap_or_default();
                    let access_token = bitbucket_util.request_token(
                        origin,
                        username.as_bstr(),
                        password.as_bstr(),
                    )?;
                    if !access_token.is_empty() {
                        self.io.set_authentication(
                            origin.into(),
                            BString::from("x-token-auth"),
                            Some(access_token),
                        );
                        ask_for_oauth_token = false;
                    }
                } else if !self.bitbucket_retry.contains_key(url) {
                    // when multiple requests fire at the same time, they will all fail and the first one resets the token to be correct above but then the others
                    // reach the code path and without this fallback they would end up throwing below
                    // see https://github.com/composer/composer/pull/11464 for more details
                    ask_for_oauth_token = false;
                    self.bitbucket_retry.insert(url.into(), true);
                } else {
                    return Err(TransportException::new(
                        bformat!("Could not authenticate against {origin}"),
                        401,
                    )
                    .into());
                }
            }

            if ask_for_oauth_token {
                let message = bformat!(
                    "\nCould not fetch {}, please create a bitbucket OAuth token to {}",
                    Url::sanitize(url),
                    if status_code == 401 || status_code == 403 {
                        "access private repos"
                    } else {
                        "go over the API rate limit"
                    }
                );
                let mut bit_bucket_util =
                    Bitbucket::new(self.io.clone(), self.config.clone(), None, None, None)?;
                if !bit_bucket_util.authorize_oauth(origin)?
                    && (!self.io.is_interactive()
                        || !bit_bucket_util
                            .authorize_oauth_interactively(origin, Some(BStr::new(&message)))?)
                {
                    return Err(TransportException::new(
                        bformat!("Could not authenticate against {origin}"),
                        401,
                    )
                    .into());
                }
            }
        } else {
            // 404s are only handled for github
            if status_code == 404 {
                return Ok(PromptAuthResult {
                    retry: false,
                    store_auth: StoreAuth::Bool(false),
                });
            }

            // fail if the console is not interactive
            if !self.io.is_interactive() {
                let message = if status_code == 401 {
                    bformat!(
                        "The '{}' URL required authentication (HTTP 401).\nYou must be using the interactive console to authenticate",
                        Url::sanitize(url)
                    )
                } else if status_code == 403 {
                    bformat!(
                        "The '{}' URL could not be accessed (HTTP 403): {}",
                        Url::sanitize(url),
                        reason.unwrap_or_default()
                    )
                } else {
                    bformat!(
                        "Unknown error code '{status_code}', reason: {}",
                        reason.unwrap_or_default()
                    )
                };

                return Err(TransportException::new(message, status_code).into());
            }

            // fail if we already have auth
            if self.io.has_authentication(origin) {
                // if two or more requests are started together for the same host, and the first
                // received authentication already, we let the others retry before failing them
                if retry_count == 0 {
                    return Ok(PromptAuthResult {
                        retry: true,
                        store_auth: StoreAuth::Bool(false),
                    });
                }

                return Err(TransportException::new(
                    bformat!(
                        "Invalid credentials (HTTP {status_code}) for '{}', aborting.",
                        Url::sanitize(url)
                    ),
                    status_code,
                )
                .into());
            }

            self.io.write_error(bformat!(
                "    Authentication required (<info>{origin}</info>):"
            ));
            let username = self.io.ask("      Username: ", InputValue::Null)?;
            let password = self.io.ask_and_hide_answer("      Password: ")?;
            self.io.set_authentication(
                origin.into(),
                BString::from(username.as_string().unwrap_or_default()),
                password,
            );
            store_auth = self.config.get_store_auths()?;
        }

        Ok(PromptAuthResult {
            retry: true,
            store_auth,
        })
    }

    pub fn add_authentication_header(
        &mut self,
        headers: Vec<BString>,
        origin: &BStr,
        url: &BStr,
    ) -> anyhow::Result<Vec<BString>> {
        trigger_error(
            "AuthHelper::addAuthenticationHeader is deprecated since Composer 2.9 use addAuthenticationOptions instead.",
            E_USER_DEPRECATED,
        );

        let mut http = HttpOptions::new();
        http.set_header_lines(headers);
        let mut options = StreamContextOptions::new();
        options.set_http(http);
        let options = self.add_authentication_options(options, origin, url)?;

        // TODO(type-model): PHP returns the header lines as they are; a custom header from
        // auth.json that is not a string is converted to one here.
        options
            .http()
            .expect("addAuthenticationOptions always leaves http an array")
            .header_lines()
    }

    pub fn add_authentication_options(
        &mut self,
        mut options: StreamContextOptions,
        origin: &BStr,
        url: &BStr,
    ) -> anyhow::Result<StreamContextOptions> {
        let http = options.http_mut();
        if http.header().is_none() {
            http.set_header(PhpMixed::List(vec![]));
        }

        let auth_origin = Self::find_auth_origin(&*self.io, origin);
        if let Some(auth_origin) = &auth_origin {
            let origin = auth_origin.as_bstr();
            let mut authentication_display_message: Option<BString> = None;
            let auth = self.io.get_authentication(origin);
            let password = auth
                .get(bstr::B("password"))
                .and_then(|v| v.clone())
                .unwrap_or_default();
            let username = auth
                .get(bstr::B("username"))
                .and_then(|v| v.clone())
                .unwrap_or_default();
            if password == "bearer" {
                options.http_mut().push_header(PhpMixed::string(bformat!(
                    "Authorization: Bearer {username}"
                )))?;
            } else if password == "custom-headers" {
                // Handle custom HTTP headers from auth.json
                #[allow(unused_assignments)]
                let mut custom_headers: PhpMixed = PhpMixed::Null;
                // PHP: if (is_string($auth['username']))
                // username field is always String in our IndexMap representation
                custom_headers = json_decode_assoc(&username)?;
                if is_array(&custom_headers) {
                    for header in custom_headers.values() {
                        options.http_mut().push_header(header.clone())?;
                    }
                    authentication_display_message = Some(BString::from(
                        "Using custom HTTP headers for authentication",
                    ));
                }
            } else if origin == "github.com" && password == "x-oauth-basic" {
                // only add the access_token if it is actually a github API URL
                if preg_is_match(php_regex!(r"{^https?://api\.github\.com/}"), url) {
                    options.http_mut().push_header(PhpMixed::string(bformat!(
                        "Authorization: token {username}"
                    )))?;
                    authentication_display_message =
                        Some(BString::from("Using GitHub token authentication"));
                }
            } else if (username == "gitlab-ci-token" || password == "gitlab-ci-token")
                && in_array_strict(
                    PhpMixed::string(origin),
                    &self.config.get_list("gitlab-domains")?,
                )
            {
                // the marker ends up in either slot depending on whether GitLab::authorizeOAuth normalized the credentials
                options.http_mut().push_header(PhpMixed::string(bformat!(
                    "JOB-TOKEN: {}",
                    if password == "gitlab-ci-token" {
                        &username
                    } else {
                        &password
                    }
                )))?;
                authentication_display_message =
                    Some(BString::from("Using GitLab CI job token authentication"));
            } else if matches!(password.as_slice(), b"oauth2" | b"private-token")
                && in_array_strict(
                    PhpMixed::string(origin),
                    &self.config.get_list("gitlab-domains")?,
                )
            {
                if password == "oauth2" {
                    options.http_mut().push_header(PhpMixed::string(bformat!(
                        "Authorization: Bearer {username}"
                    )))?;
                    authentication_display_message =
                        Some(BString::from("Using GitLab OAuth token authentication"));
                } else {
                    options
                        .http_mut()
                        .push_header(PhpMixed::string(bformat!("PRIVATE-TOKEN: {username}")))?;
                    authentication_display_message =
                        Some(BString::from("Using GitLab private token authentication"));
                }
            } else if origin == "bitbucket.org"
                && url != Bitbucket::OAUTH2_ACCESS_TOKEN_URL
                && username == "x-token-auth"
            {
                if !self.is_public_bit_bucket_download(url) {
                    options.http_mut().push_header(PhpMixed::string(bformat!(
                        "Authorization: Bearer {password}"
                    )))?;
                    authentication_display_message =
                        Some(BString::from("Using Bitbucket OAuth token authentication"));
                }
            } else if username == "client-certificate" {
                let existing_ssl = options
                    .get("ssl")
                    .filter(|ssl| !ssl.is_null())
                    .unwrap_or(PhpMixed::Array(IndexMap::new()));
                let decoded = json_decode_assoc(&password)?;
                for (position, argument) in [(1, &existing_ssl), (2, &decoded)] {
                    if !matches!(argument, PhpMixed::List(_) | PhpMixed::Array(_)) {
                        return Err(TypeError::new(bformat!(
                            "array_merge(): Argument #{position} must be of type array, {} given",
                            get_debug_type(argument)
                        ))
                        .into());
                    }
                }
                options.insert("ssl", array_merge(existing_ssl, decoded))?;
                authentication_display_message =
                    Some(BString::from("Using SSL client certificate"));
            } else {
                let auth_str = base64_encode(bformat!("{username}:{password}"));
                options.http_mut().push_header(PhpMixed::string(bformat!(
                    "Authorization: Basic {auth_str}"
                )))?;
                authentication_display_message = Some(bformat!(
                    "Using HTTP basic authentication with username \"{}\"",
                    Url::sanitize_username(&username)
                ));
            }

            if let Some(display_message) = &authentication_display_message {
                let already_displayed =
                    self.displayed_origin_authentications.get(origin) == Some(display_message);
                if !already_displayed {
                    self.io
                        .write_error_with_verbosity(display_message, io_interface::DEBUG);
                    self.displayed_origin_authentications
                        .insert(origin.into(), display_message.clone());
                }
            }
        }

        Ok(options)
    }

    pub fn find_auth_origin(io: &dyn IOInterface, origin: &BStr) -> Option<BString> {
        if io.has_authentication(origin) {
            return Some(origin.to_owned());
        }
        if matches!(origin.as_bytes(), b"api.bitbucket.org" | b"api.github.com") {
            let canonical = str_replace("api.", "", origin);
            if io.has_authentication(canonical.as_bstr()) {
                return Some(canonical);
            }
        }
        None
    }

    pub fn is_public_bit_bucket_download(&self, url_to_bit_bucket_file: &BStr) -> bool {
        let parsed = parse_url(url_to_bit_bucket_file);
        let domain_str = parsed
            .as_ref()
            .and_then(|parsed| parsed.host.clone())
            .unwrap_or_default();
        if strpos(&domain_str, "bitbucket.org").is_none() {
            // Bitbucket downloads are hosted on amazonaws.
            // We do not need to authenticate there at all
            return true;
        }

        let path_str = parsed
            .as_ref()
            .and_then(|parsed| parsed.path.clone())
            .unwrap_or_default();

        // Path for a public download follows this pattern /{user}/{repo}/downloads/{whatever}
        // {@link https://blog.bitbucket.org/2009/04/12/new-feature-downloads/}
        let path_parts = explode("/", &path_str);

        path_parts.len() as i64 >= 4 && path_parts.get(3).is_some_and(|s| s == "downloads")
    }
}
