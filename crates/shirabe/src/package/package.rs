//! ref: composer/src/Composer/Package/Package.php sha1:6df75479371cb7ee94aa58a4588633f793eeeaf9

use crate::package::version::VersionParser;
use crate::package::{BasePackage, DisplayMode, Link, PackageInterface};
use crate::repository::{RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle};
use crate::util::ComposerMirror;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    E_USER_NOTICE, LogicException, PhpDisplay, PhpMixed, PhpProp, PregMatches, bformat,
    ctype_digit, date_create, impl_php_class, ltrim_chars, php_regex, preg_is_match, preg_replace,
    preg_replace_callback, strpos, strtolower, trigger_error,
};

/// Mirror entry, e.g. `['url' => 'https://...', 'preferred' => true]`.
#[derive(Debug, Clone)]
pub struct Mirror {
    pub url: BString,
    pub preferred: bool,
}

/// Core package definitions that are needed to resolve dependencies and install packages
#[derive(Debug, Clone)]
pub struct Package {
    id: PhpProp<i64>,
    name: BString,
    pretty_name: BString,
    /// Back-reference to the owning repository. `Weak` breaks the repository -> packages cycle.
    repository: PhpProp<Option<RepositoryInterfaceWeakHandle>>,

    r#type: PhpProp<Option<BString>>,
    target_dir: PhpProp<Option<BString>>,
    /// `'source'` | `'dist'` | `null`
    installation_source: PhpProp<Option<BString>>,
    source_type: PhpProp<Option<BString>>,
    source_url: PhpProp<Option<BString>>,
    source_reference: PhpProp<Option<BString>>,
    source_mirrors: PhpProp<Option<std::rc::Rc<Vec<Mirror>>>>,
    dist_type: PhpProp<Option<BString>>,
    dist_url: PhpProp<Option<BString>>,
    dist_reference: PhpProp<Option<BString>>,
    dist_sha1_checksum: PhpProp<Option<BString>>,
    dist_mirrors: PhpProp<Option<std::rc::Rc<Vec<Mirror>>>>,
    version: PhpProp<BString>,
    pretty_version: PhpProp<BString>,
    release_date: PhpProp<Option<chrono::DateTime<chrono::FixedOffset>>>,
    published_date: PhpProp<Option<chrono::DateTime<chrono::FixedOffset>>>,
    /// unparsed `time`, parsed on first getReleaseDate() call
    release_date_raw: PhpProp<Option<BString>>,
    /// unparsed `published-time`, parsed on first getPublishedDate() call
    published_date_raw: PhpProp<Option<BString>>,
    extra: PhpProp<std::rc::Rc<IndexMap<BString, PhpMixed>>>,
    binaries: PhpProp<std::rc::Rc<Vec<BString>>>,
    dev: PhpProp<bool>,
    /// `'stable'` | `'RC'` | `'beta'` | `'alpha'` | `'dev'`
    stability: PhpProp<BString>,
    notification_url: PhpProp<Option<BString>>,

    requires: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    conflicts: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    provides: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    replaces: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    dev_requires: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    suggests: PhpProp<std::rc::Rc<IndexMap<BString, BString>>>,
    autoload: PhpProp<std::rc::Rc<IndexMap<BString, PhpMixed>>>,
    dev_autoload: PhpProp<std::rc::Rc<IndexMap<BString, PhpMixed>>>,
    include_paths: PhpProp<std::rc::Rc<Vec<BString>>>,
    is_default_branch: PhpProp<bool>,
    transport_options: PhpProp<std::rc::Rc<IndexMap<BString, PhpMixed>>>,
    php_ext: PhpProp<Option<std::rc::Rc<IndexMap<BString, PhpMixed>>>>,
}

#[php_binding(r"Composer\Package\Package", members = (instance, constructor))]
impl Package {
    /// Creates a new in memory package.
    #[php(name = "__construct")]
    pub fn new(name: BString, version: BString, pretty_version: BString) -> Self {
        let stability = VersionParser::parse_stability(&version);
        let dev = stability == "dev";
        Self {
            id: PhpProp::new(-1),
            name: strtolower(&name),
            pretty_name: name,
            repository: PhpProp::new(None),
            r#type: PhpProp::new(None),
            target_dir: PhpProp::new(None),
            installation_source: PhpProp::new(None),
            source_type: PhpProp::new(None),
            source_url: PhpProp::new(None),
            source_reference: PhpProp::new(None),
            source_mirrors: PhpProp::new(None),
            dist_type: PhpProp::new(None),
            dist_url: PhpProp::new(None),
            dist_reference: PhpProp::new(None),
            dist_sha1_checksum: PhpProp::new(None),
            dist_mirrors: PhpProp::new(None),
            version: PhpProp::new(version),
            pretty_version: PhpProp::new(pretty_version),
            release_date: PhpProp::new(None),
            published_date: PhpProp::new(None),
            release_date_raw: PhpProp::new(None),
            published_date_raw: PhpProp::new(None),
            extra: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            binaries: PhpProp::new(std::rc::Rc::new(Vec::new())),
            dev: PhpProp::new(dev),
            stability: PhpProp::new(stability),
            notification_url: PhpProp::new(None),
            requires: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            conflicts: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            provides: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            replaces: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            dev_requires: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            suggests: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            autoload: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            dev_autoload: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            include_paths: PhpProp::new(std::rc::Rc::new(Vec::new())),
            is_default_branch: PhpProp::new(false),
            transport_options: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            php_ext: PhpProp::new(None),
        }
    }

    pub fn is_dev(&self) -> bool {
        self.dev.cloned()
    }

    pub fn set_type(&self, r#type: BString) {
        self.r#type.set(Some(r#type));
    }

    pub fn get_type(&self) -> BString {
        self.r#type
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "library".into())
    }

    pub fn get_stability(&self) -> BString {
        self.stability.cloned()
    }

    pub fn set_target_dir(&self, target_dir: Option<BString>) {
        self.target_dir.set(target_dir);
    }

    pub fn get_target_dir(&self) -> Option<BString> {
        let target_dir = self.target_dir.cloned()?;

        if strpos(&target_dir, ".").is_none() {
            return Some(ltrim_chars(&target_dir, "/"));
        }

        let replaced = preg_replace(
            php_regex!("{ (?:^|[\\\\/]+) \\.\\.? (?:[\\\\/]+|$) (?:\\.\\.? (?:[\\\\/]+|$) )*}x"),
            "/",
            &target_dir,
        );
        Some(ltrim_chars(&replaced, "/"))
    }

    pub fn set_extra(&self, extra: IndexMap<BString, PhpMixed>) {
        self.extra.set(std::rc::Rc::new(extra));
    }

    pub fn get_extra(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.extra.cloned()
    }

    pub fn set_binaries(&self, binaries: Vec<BString>) {
        self.binaries.set(std::rc::Rc::new(binaries));
    }

    pub fn get_binaries(&self) -> std::rc::Rc<Vec<BString>> {
        self.binaries.cloned()
    }

    pub fn set_installation_source(&self, r#type: Option<BString>) {
        self.installation_source.set(r#type);
    }

    pub fn get_installation_source(&self) -> Option<BString> {
        self.installation_source.cloned()
    }

    pub fn set_source_type(&self, r#type: Option<BString>) {
        self.source_type.set(r#type);
    }

    pub fn get_source_type(&self) -> Option<BString> {
        self.source_type.cloned()
    }

    pub fn set_source_url(&self, url: Option<BString>) {
        self.source_url.set(url);
    }

    pub fn get_source_url(&self) -> Option<BString> {
        self.source_url.cloned()
    }

    pub fn set_source_reference(&self, reference: Option<BString>) {
        self.source_reference.set(reference);
    }

    pub fn get_source_reference(&self) -> Option<BString> {
        self.source_reference.cloned()
    }

    pub fn set_source_mirrors(&self, mirrors: Option<Vec<Mirror>>) {
        self.source_mirrors.set(mirrors.map(std::rc::Rc::new));
    }

    pub fn get_source_mirrors(&self) -> Option<std::rc::Rc<Vec<Mirror>>> {
        self.source_mirrors.cloned()
    }

    pub fn get_source_urls(&self) -> Vec<BString> {
        self.get_urls(
            self.source_url.cloned().as_deref().map(|s| s.as_bstr()),
            self.source_mirrors.cloned().as_deref(),
            self.source_reference
                .cloned()
                .as_deref()
                .map(|s| s.as_bstr()),
            self.source_type.cloned().as_deref().map(|s| s.as_bstr()),
            BStr::new("source"),
        )
    }

    pub fn set_dist_type(&self, r#type: Option<BString>) {
        self.dist_type.set(r#type.filter(|t| !t.is_empty()));
    }

    pub fn get_dist_type(&self) -> Option<BString> {
        self.dist_type.cloned()
    }

    pub fn set_dist_url(&self, url: Option<BString>) {
        self.dist_url.set(url.filter(|u| !u.is_empty()));
    }

    pub fn get_dist_url(&self) -> Option<BString> {
        self.dist_url.cloned()
    }

    pub fn set_dist_reference(&self, reference: Option<BString>) {
        self.dist_reference.set(reference);
    }

    pub fn get_dist_reference(&self) -> Option<BString> {
        self.dist_reference.cloned()
    }

    pub fn set_dist_sha1_checksum(&self, sha1checksum: Option<BString>) {
        self.dist_sha1_checksum.set(sha1checksum);
    }

    pub fn get_dist_sha1_checksum(&self) -> Option<BString> {
        self.dist_sha1_checksum.cloned()
    }

    pub fn set_dist_mirrors(&self, mirrors: Option<Vec<Mirror>>) {
        self.dist_mirrors.set(mirrors.map(std::rc::Rc::new));
    }

    pub fn get_dist_mirrors(&self) -> Option<std::rc::Rc<Vec<Mirror>>> {
        self.dist_mirrors.cloned()
    }

    pub fn get_dist_urls(&self) -> Vec<BString> {
        self.get_urls(
            self.dist_url.cloned().as_deref().map(|s| s.as_bstr()),
            self.dist_mirrors.cloned().as_deref(),
            self.dist_reference.cloned().as_deref().map(|s| s.as_bstr()),
            self.dist_type.cloned().as_deref().map(|s| s.as_bstr()),
            BStr::new("dist"),
        )
    }

    pub fn get_transport_options(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.transport_options.cloned()
    }

    pub fn set_transport_options(&self, options: IndexMap<BString, PhpMixed>) {
        self.transport_options.set(std::rc::Rc::new(options));
    }

    pub fn get_version(&self) -> BString {
        self.version.cloned()
    }

    pub fn get_pretty_version(&self) -> BString {
        self.pretty_version.cloned()
    }

    pub fn set_release_date(&self, release_date: Option<chrono::DateTime<chrono::FixedOffset>>) {
        self.release_date.set(release_date);
        self.release_date_raw.set(None);
    }

    /// Sets the release date from a raw string, parsed lazily as most loaded packages never need it
    pub fn set_release_date_string(&self, release_date: BString) {
        self.release_date.set(None);
        self.release_date_raw.set(Some(release_date));
    }

    pub fn get_release_date(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        if let Some(release_date) = self.release_date_raw.cloned() {
            self.release_date
                .set(Self::parse_date_string(&release_date));
            self.release_date_raw.set(None);
        }

        self.release_date.cloned()
    }

    pub fn set_published_date(
        &self,
        published_date: Option<chrono::DateTime<chrono::FixedOffset>>,
    ) {
        self.published_date.set(published_date);
        self.published_date_raw.set(None);
    }

    /// Sets the published date from a raw string, parsed lazily as most loaded packages never need it
    pub fn set_published_date_string(&self, published_date: BString) {
        self.published_date.set(None);
        self.published_date_raw.set(Some(published_date));
    }

    pub fn get_published_date(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        if let Some(published_date) = self.published_date_raw.cloned() {
            self.published_date
                .set(Self::parse_date_string(&published_date));
            self.published_date_raw.set(None);
        }

        self.published_date.cloned()
    }

    fn parse_date_string(date: &BString) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        let date = if ctype_digit(date) {
            bformat!("@{date}")
        } else {
            date.clone()
        };

        date_create(date).ok()
    }

    /// Set the required packages
    pub fn set_requires(&self, mut requires: IndexMap<BString, Link>) {
        if requires.contains_key(b"0".as_slice()) {
            requires = self.convert_links_to_map(requires, BStr::new("setRequires"));
        }

        self.requires.set(std::rc::Rc::new(requires));
    }

    pub fn get_requires(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.requires.cloned()
    }

    pub fn set_conflicts(&self, mut conflicts: IndexMap<BString, Link>) {
        if conflicts.contains_key(b"0".as_slice()) {
            conflicts = self.convert_links_to_map(conflicts, BStr::new("setConflicts"));
        }

        self.conflicts.set(std::rc::Rc::new(conflicts));
    }

    pub fn get_conflicts(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.conflicts.cloned()
    }

    pub fn set_provides(&self, mut provides: IndexMap<BString, Link>) {
        if provides.contains_key(b"0".as_slice()) {
            provides = self.convert_links_to_map(provides, BStr::new("setProvides"));
        }

        self.provides.set(std::rc::Rc::new(provides));
    }

    pub fn get_provides(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.provides.cloned()
    }

    pub fn set_replaces(&self, mut replaces: IndexMap<BString, Link>) {
        if replaces.contains_key(b"0".as_slice()) {
            replaces = self.convert_links_to_map(replaces, BStr::new("setReplaces"));
        }

        self.replaces.set(std::rc::Rc::new(replaces));
    }

    pub fn get_replaces(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.replaces.cloned()
    }

    pub fn set_dev_requires(&self, mut dev_requires: IndexMap<BString, Link>) {
        if dev_requires.contains_key(b"0".as_slice()) {
            dev_requires = self.convert_links_to_map(dev_requires, BStr::new("setDevRequires"));
        }

        self.dev_requires.set(std::rc::Rc::new(dev_requires));
    }

    pub fn get_dev_requires(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.dev_requires.cloned()
    }

    pub fn set_suggests(&self, suggests: IndexMap<BString, BString>) {
        self.suggests.set(std::rc::Rc::new(suggests));
    }

    pub fn get_suggests(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        self.suggests.cloned()
    }

    pub fn set_autoload(&self, autoload: IndexMap<BString, PhpMixed>) {
        self.autoload.set(std::rc::Rc::new(autoload));
    }

    pub fn get_autoload(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.autoload.cloned()
    }

    pub fn set_dev_autoload(&self, dev_autoload: IndexMap<BString, PhpMixed>) {
        self.dev_autoload.set(std::rc::Rc::new(dev_autoload));
    }

    pub fn get_dev_autoload(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.dev_autoload.cloned()
    }

    pub fn set_include_paths(&self, include_paths: Vec<BString>) {
        self.include_paths.set(std::rc::Rc::new(include_paths));
    }

    pub fn get_include_paths(&self) -> std::rc::Rc<Vec<BString>> {
        self.include_paths.cloned()
    }

    pub fn set_php_ext(&self, php_ext: Option<IndexMap<BString, PhpMixed>>) {
        self.php_ext.set(php_ext.map(std::rc::Rc::new));
    }

    pub fn get_php_ext(&self) -> Option<std::rc::Rc<IndexMap<BString, PhpMixed>>> {
        self.php_ext.cloned()
    }

    pub fn set_notification_url(&self, notification_url: BString) {
        self.notification_url.set(Some(notification_url));
    }

    pub fn get_notification_url(&self) -> Option<BString> {
        self.notification_url.cloned()
    }

    pub fn set_is_default_branch(&self, default_branch: bool) {
        self.is_default_branch.set(default_branch);
    }

    pub fn is_default_branch(&self) -> bool {
        self.is_default_branch.cloned()
    }

    pub fn set_source_dist_references(&self, reference: BString) {
        self.set_source_reference(Some(reference.clone()));

        if let Some((dist_url, _)) = self
            .get_dist_url()
            .and_then(|url| Self::replace_dist_url_reference(url.as_bstr(), reference.as_bstr()))
        {
            self.set_dist_reference(Some(reference));
            self.set_dist_url(Some(dist_url));
        } else if self.get_dist_reference().is_some() {
            // update the dist reference if there was one, but if none was provided ignore it
            self.set_dist_reference(Some(reference));
        }
    }

    /// Replaces the commit hash in a dist URL by the given reference
    ///
    /// Returns the new URL and the number of replacements done, or None if the URL is not in a format
    /// which allows replacing the reference
    pub(crate) fn replace_dist_url_reference(
        dist_url: &BStr,
        reference: &BStr,
    ) -> Option<(BString, usize)> {
        // only bitbucket, codeberg, github and gitlab have auto generated dist URLs that easily allow replacing the reference in the dist URL
        // TODO generalize this a bit for self-managed/on-prem versions? Some kind of replace token in dist urls which allow this?
        if !preg_is_match(
            php_regex!(
                "{^https?://(?:(?:www\\.)?bitbucket\\.org|(api\\.)?github\\.com|(?:www\\.)?gitlab\\.com|codeberg\\.org)/}i"
            ),
            dist_url,
        ) {
            return None;
        }

        // Regex pattern compatibility:
        // The `regex` crate has no look-around, so
        // `(?<=/|sha=)[a-f0-9]{40}(?=/|(?:\.zip)?(?:$|\?))` is rewritten to capture the boundary delimiters instead of asserting them, and the
        // callback re-emits them around the replaced reference. Unlike the zero-width
        // lookaround, the capturing version consumes its boundary delimiter, so two 40-hex
        // SHAs sharing a single `/` between them would not both match; harmless here since a
        // dist URL never carries more than one SHA reference.
        let mut count = 0;
        let dist_url = preg_replace_callback(
            php_regex!("{(/|sha=)[a-f0-9]{40}(/|(?:\\.zip)?(?:$|\\?))}i"),
            |m: &PregMatches| -> anyhow::Result<BString> {
                count += 1;
                Ok(bformat!(
                    "{}{reference}{}",
                    m.get(1).unwrap_or_default(),
                    m.get(2).unwrap_or_default()
                ))
            },
            dist_url,
        )
        .expect("the replacement callback cannot fail");
        Some((dist_url, count))
    }

    /// Replaces current version and pretty version with passed values.
    /// It also sets stability.
    pub fn replace_version(&self, version: BString, pretty_version: BString) {
        let stability = VersionParser::parse_stability(&version);
        self.version.set(version);
        self.pretty_version.set(pretty_version);

        self.dev.set(stability == "dev");
        self.stability.set(stability);
    }

    fn get_urls(
        &self,
        url: Option<&BStr>,
        mirrors: Option<&Vec<Mirror>>,
        r#ref: Option<&BStr>,
        r#type: Option<&BStr>,
        url_type: &BStr,
    ) -> Vec<BString> {
        let url = match url {
            Some(u) if !u.is_empty() => u,
            _ => return Vec::new(),
        };
        let version = self.version.cloned();
        let pretty_version = self.pretty_version.cloned();

        let url = if url_type == "dist" && strpos(url, "%").is_some() {
            ComposerMirror::process_url(
                url,
                self.name.as_bstr(),
                version.as_bstr(),
                r#ref,
                r#type,
                Some(pretty_version.as_bstr()),
            )
        } else {
            BString::from(url)
        };

        let mut urls: Vec<BString> = vec![url.clone()];
        if let Some(mirrors) = mirrors {
            for mirror in mirrors {
                let mirror_url = if url_type == "dist" {
                    ComposerMirror::process_url(
                        mirror.url.as_bstr(),
                        self.name.as_bstr(),
                        version.as_bstr(),
                        r#ref,
                        r#type,
                        Some(pretty_version.as_bstr()),
                    )
                } else if url_type == "source" && r#type.is_some_and(|t| t == "git") {
                    ComposerMirror::process_git_url(
                        mirror.url.as_bstr(),
                        self.name.as_bstr(),
                        url.as_bstr(),
                        r#type,
                    )
                } else if url_type == "source" && r#type.is_some_and(|t| t == "hg") {
                    ComposerMirror::process_hg_url(
                        mirror.url.as_bstr(),
                        self.name.as_bstr(),
                        url.as_bstr(),
                        r#type.unwrap_or_default(),
                    )
                } else {
                    continue;
                };
                if !urls.contains(&mirror_url) {
                    if mirror.preferred {
                        urls.insert(0, mirror_url);
                    } else {
                        urls.push(mirror_url);
                    }
                }
            }
        }

        urls
    }

    fn convert_links_to_map(
        &self,
        links: IndexMap<BString, Link>,
        source: &BStr,
    ) -> IndexMap<BString, Link> {
        trigger_error(
            bformat!(
                "Package::{source} must be called with a map of lowercased package name => Link object, got a indexed array, this is deprecated and you should fix your usage."
            ),
            E_USER_NOTICE,
        );
        let mut new_links: IndexMap<BString, Link> = IndexMap::new();
        for (_k, link) in links {
            new_links.insert(BString::from(link.get_target()), link);
        }

        new_links
    }
}

impl BasePackage for Package {
    fn id(&self) -> i64 {
        self.id.cloned()
    }

    fn name(&self) -> &BStr {
        self.name.as_bstr()
    }

    fn pretty_name(&self) -> &BStr {
        self.pretty_name.as_bstr()
    }

    fn repository_opt(&self) -> Option<RepositoryInterfaceHandle> {
        self.repository
            .cloned()
            .and_then(|w| w.upgrade())
            .map(RepositoryInterfaceHandle::from_rc)
    }

    fn take_repository(&self) -> Option<RepositoryInterfaceHandle> {
        self.repository
            .take()
            .and_then(|w| w.upgrade())
            .map(RepositoryInterfaceHandle::from_rc)
    }
}

impl_php_class!(Package, r"Composer\Package\Package");

impl PackageInterface for Package {
    fn get_name(&self) -> &BStr {
        self.name.as_bstr()
    }
    fn get_pretty_name(&self) -> &BStr {
        self.pretty_name.as_bstr()
    }
    fn get_names(&self, provides: bool) -> Vec<BString> {
        let mut names: IndexSet<BString> = IndexSet::new();
        names.insert(BString::from(self.get_name()));

        if provides {
            for (_, link) in self.get_provides().iter() {
                names.insert(BString::from(link.get_target()));
            }
        }

        for (_, link) in self.get_replaces().iter() {
            names.insert(BString::from(link.get_target()));
        }

        names.into_iter().collect()
    }
    fn set_id(&self, id: i64) {
        self.id.set(id);
    }
    fn get_id(&self) -> i64 {
        self.id.cloned()
    }
    fn is_dev(&self) -> bool {
        Package::is_dev(self)
    }
    fn get_type(&self) -> BString {
        Package::get_type(self)
    }
    fn get_target_dir(&self) -> Option<BString> {
        Package::get_target_dir(self)
    }
    fn get_extra(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        Package::get_extra(self)
    }
    fn set_installation_source(&self, r#type: Option<BString>) {
        Package::set_installation_source(self, r#type);
    }
    fn get_installation_source(&self) -> Option<BString> {
        Package::get_installation_source(self)
    }
    fn get_source_type(&self) -> Option<BString> {
        Package::get_source_type(self)
    }
    fn get_source_url(&self) -> Option<BString> {
        Package::get_source_url(self)
    }
    fn get_source_urls(&self) -> Vec<BString> {
        Package::get_source_urls(self)
    }
    fn get_source_reference(&self) -> Option<BString> {
        Package::get_source_reference(self)
    }
    fn get_source_mirrors(&self) -> Option<std::rc::Rc<Vec<Mirror>>> {
        Package::get_source_mirrors(self)
    }
    fn set_source_mirrors(&self, mirrors: Option<Vec<Mirror>>) {
        Package::set_source_mirrors(self, mirrors);
    }
    fn get_dist_type(&self) -> Option<BString> {
        Package::get_dist_type(self)
    }
    fn get_dist_url(&self) -> Option<BString> {
        Package::get_dist_url(self)
    }
    fn get_dist_urls(&self) -> Vec<BString> {
        Package::get_dist_urls(self)
    }
    fn get_dist_reference(&self) -> Option<BString> {
        Package::get_dist_reference(self)
    }
    fn get_dist_sha1_checksum(&self) -> Option<BString> {
        Package::get_dist_sha1_checksum(self)
    }
    fn get_dist_mirrors(&self) -> Option<std::rc::Rc<Vec<Mirror>>> {
        Package::get_dist_mirrors(self)
    }
    fn set_dist_mirrors(&self, mirrors: Option<Vec<Mirror>>) {
        Package::set_dist_mirrors(self, mirrors);
    }
    fn get_version(&self) -> BString {
        Package::get_version(self)
    }
    fn get_pretty_version(&self) -> BString {
        Package::get_pretty_version(self)
    }
    fn get_full_pretty_version(&self, truncate: bool, display_mode: DisplayMode) -> BString {
        BasePackage::get_full_pretty_version(self, truncate, display_mode)
    }
    fn get_release_date(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        Package::get_release_date(self)
    }

    fn get_published_date(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        Package::get_published_date(self)
    }
    fn get_stability(&self) -> BString {
        Package::get_stability(self)
    }
    fn get_requires(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        Package::get_requires(self)
    }
    fn get_conflicts(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        Package::get_conflicts(self)
    }
    fn get_provides(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        Package::get_provides(self)
    }
    fn get_replaces(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        Package::get_replaces(self)
    }
    fn get_dev_requires(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        Package::get_dev_requires(self)
    }
    fn get_suggests(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        Package::get_suggests(self)
    }
    fn get_autoload(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        Package::get_autoload(self)
    }
    fn get_dev_autoload(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        Package::get_dev_autoload(self)
    }
    fn get_include_paths(&self) -> std::rc::Rc<Vec<BString>> {
        Package::get_include_paths(self)
    }
    fn get_php_ext(&self) -> Option<std::rc::Rc<IndexMap<BString, PhpMixed>>> {
        Package::get_php_ext(self)
    }
    fn set_repository(&self, repository: RepositoryInterfaceHandle) -> anyhow::Result<()> {
        if let Some(existing) = self.repository.cloned().and_then(|w| w.upgrade())
            && !std::rc::Rc::ptr_eq(&existing, repository.as_rc())
        {
            return Err(LogicException::new(BString::from(
                "A package can only be added to one repository",
            ))
            .into());
        }
        self.repository.set(Some(repository.downgrade()));
        Ok(())
    }
    fn get_repository(&self) -> Option<RepositoryInterfaceHandle> {
        self.repository_opt()
    }
    fn get_binaries(&self) -> std::rc::Rc<Vec<BString>> {
        Package::get_binaries(self)
    }
    fn get_unique_name(&self) -> BString {
        bformat!("{}-{}", self.get_name(), self.version.cloned())
    }
    fn get_notification_url(&self) -> Option<BString> {
        Package::get_notification_url(self)
    }
    fn get_pretty_string(&self) -> BString {
        bformat!(
            "{} {}",
            self.get_pretty_name(),
            self.pretty_version.cloned()
        )
    }
    fn is_default_branch(&self) -> bool {
        Package::is_default_branch(self)
    }
    fn get_transport_options(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        Package::get_transport_options(self)
    }
    fn set_transport_options(&self, options: IndexMap<BString, PhpMixed>) {
        Package::set_transport_options(self, options);
    }
    fn set_source_reference(&self, reference: Option<BString>) {
        Package::set_source_reference(self, reference);
    }
    fn set_source_url(&self, url: Option<BString>) {
        Package::set_source_url(self, url);
    }
    fn set_dist_url(&self, url: Option<BString>) {
        Package::set_dist_url(self, url);
    }
    fn set_dist_type(&self, r#type: Option<BString>) {
        Package::set_dist_type(self, r#type);
    }
    fn set_dist_reference(&self, reference: Option<BString>) {
        Package::set_dist_reference(self, reference);
    }
    fn set_source_dist_references(&self, reference: BString) {
        Package::set_source_dist_references(self, reference);
    }
}

impl PhpDisplay for Package {
    fn fmt(&self, out: &mut BString) {
        out.extend_from_slice(&self.get_unique_name());
    }
}
