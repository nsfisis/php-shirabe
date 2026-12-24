//! ref: composer/src/Composer/SelfUpdate/Versions.php sha1:7e19698faca5557582b69f950c23c887ed4d65bd

use crate::config::Config;
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::util::{HttpDownloader, StreamContextOptions};
use bstr::{B, BStr, BString, ByteSlice as _};
use chrono::Datelike as _;
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, PHP_EOL, PhpMixed, ToPhpString, UnexpectedValueException, bformat,
    implode, intval, path_from_bytes, php_regex, php_str, preg_is_match, preg_match, trim,
};

/// The array `getMaintenanceWarning()` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceWarning {
    /// 'eol' or 'critical-security'
    pub r#type: &'static BStr,
    pub version: BString,
    pub until: Option<BString>,
    pub lts: bool,
}

pub struct Versions {
    http_downloader: std::rc::Rc<HttpDownloader>,
    config: std::rc::Rc<Config>,
    channel: Option<BString>,
    versions_data: Option<PhpMixed>,
}

impl std::fmt::Debug for Versions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Versions")
            .field("channel", &self.channel)
            .finish()
    }
}

impl Versions {
    pub const CHANNELS: &'static [&'static BStr] = &[
        php_str(b"stable"),
        php_str(b"preview"),
        php_str(b"snapshot"),
        php_str(b"1"),
        php_str(b"2"),
        php_str(b"2.2"),
    ];

    pub fn new(config: std::rc::Rc<Config>, http_downloader: std::rc::Rc<HttpDownloader>) -> Self {
        Self {
            http_downloader,
            config,
            channel: None,
            versions_data: None,
        }
    }

    pub fn get_channel(&mut self) -> anyhow::Result<BString> {
        if let Some(ref ch) = self.channel {
            return Ok(ch.clone());
        }

        let channel_file = bformat!("{}/update-channel", self.config.get_home()?.as_bstr());
        let channel_file = path_from_bytes(&channel_file);
        if channel_file.exists() {
            let channel = trim(std::fs::read(channel_file)?);
            if let Some(channel) = ["stable", "preview", "snapshot", "2.2"]
                .into_iter()
                .find(|known| channel == *known)
            {
                self.channel = Some(channel.to_php_string());
                return Ok(channel.to_php_string());
            }
        }

        self.channel = Some(BString::from("stable"));
        Ok(BString::from("stable"))
    }

    pub fn set_channel(
        &mut self,
        channel: BString,
        io: Option<std::rc::Rc<dyn IOInterface>>,
    ) -> anyhow::Result<Result<(), InvalidArgumentException>> {
        if !Self::CHANNELS.contains(&channel.as_bstr()) {
            return Ok(Err(InvalidArgumentException::new(bformat!(
                "Invalid channel {channel}, must be one of: {}",
                implode(", ", Self::CHANNELS)
            ))));
        }

        let channel_file = bformat!("{}/update-channel", self.config.get_home()?.as_bstr());
        let channel_file = path_from_bytes(&channel_file);
        self.channel = Some(channel.clone());

        // rewrite '2' and '1' channels to stable for future self-updates, but LTS ones like '2.2' remain pinned
        let stored_channel = if preg_is_match(php_regex!(r"{^\d+$}D"), &channel) {
            BString::from("stable")
        } else {
            channel
        };

        let previously_stored: Option<BString> = if channel_file.exists() {
            Some(trim(std::fs::read(channel_file)?))
        } else {
            None
        };
        std::fs::write(channel_file, bformat!("{stored_channel}{PHP_EOL}"))?;

        if let Some(io) = io
            && previously_stored
                .as_ref()
                .is_none_or(|stored| *stored != stored_channel)
        {
            io.write_error(bformat!("Storing \"<info>{stored_channel}</info>\" as default update channel for the next self-update run."));
        }

        Ok(Ok(()))
    }

    pub fn get_latest(
        &mut self,
        channel: Option<&BStr>,
    ) -> anyhow::Result<Result<IndexMap<BString, PhpMixed>, UnexpectedValueException>> {
        let versions = self.get_versions_data()?;
        let effective_channel = match channel {
            Some(c) => c.to_owned(),
            None => self.get_channel()?,
        };

        if let PhpMixed::Array(ref map) = versions
            && let Some(channel_versions) = map.get(B(&effective_channel))
            && let PhpMixed::List(ref list) = *channel_versions
        {
            for version in list {
                if let PhpMixed::Array(ref v) = *version {
                    let min_php = v.get(B("min-php")).and_then(|p| p.as_int()).unwrap_or(0);
                    if min_php <= shirabe_php_rpc::get_php_version()?.version_id {
                        return Ok(Ok(v
                            .iter()
                            .map(|(k, val)| (k.clone(), val.clone()))
                            .collect()));
                    }
                }
            }
        }

        Ok(Err(UnexpectedValueException::new(bformat!(
            "There is no version of Composer available for your PHP version ({})",
            shirabe_php_rpc::get_php_version()?.version
        ))))
    }

    /// Returns the newest version in the channel that is not installable because it requires a newer PHP
    /// version than the one currently running, if any.
    ///
    /// Versions are listed newest-first and getLatest() returns the first installable one, so the newest
    /// PHP-blocked version (if there is one) is the very first entry, sitting before whatever getLatest()
    /// resolved to. This lets self-update explain why a user is pinned to an older line.
    pub fn get_newer_php_blocked_version(
        &mut self,
        channel: Option<&BStr>,
    ) -> anyhow::Result<Option<IndexMap<BString, PhpMixed>>> {
        let versions = self.get_versions_data()?;

        let channel = match channel {
            Some(channel) if !channel.is_empty() => channel.to_owned(),
            _ => self.get_channel()?,
        };

        let newest = versions
            .get(&channel)
            .and_then(|channel_versions| channel_versions.as_list())
            .and_then(|channel_versions| channel_versions.first())
            .and_then(|newest| newest.as_array());
        if let Some(newest) = newest {
            let min_php = newest
                .get(B("min-php"))
                .and_then(|min_php| min_php.as_int())
                .unwrap_or(0);
            if min_php > shirabe_php_rpc::get_php_version()?.version_id {
                return Ok(Some(newest.clone()));
            }
        }

        Ok(None)
    }

    /// Classifies a resolved version entry for self-update maintenance warnings.
    ///
    /// Returns null for actively-maintained ('bugfix') or security-only versions, and for
    /// 'critical-security' versions whose end of life is still more than 6 months away. The fields are
    /// optional so a versions response missing them (or an unknown future maintenance status) never
    /// produces a warning rather than failing.
    pub fn get_maintenance_warning(
        entry: &IndexMap<BString, PhpMixed>,
        now: chrono::DateTime<chrono::FixedOffset>,
    ) -> Option<MaintenanceWarning> {
        let string = |key: &[u8]| {
            entry
                .get(key)
                .and_then(|value| value.as_string())
                .map(BString::from)
        };
        let maintenance = string(b"maintenance");
        let until = string(b"maintenance-until");
        let warning = |r#type| MaintenanceWarning {
            r#type,
            version: string(b"version").unwrap_or_default(),
            until: until.clone(),
            lts: entry
                .get(B("lts"))
                .and_then(|lts| lts.as_bool())
                .unwrap_or(false),
        };

        if maintenance.as_ref().is_some_and(|m| m == "eol") {
            return Some(warning(BStr::new("eol")));
        }

        if maintenance
            .as_ref()
            .is_some_and(|m| m == "critical-security")
        {
            let parsed = until.as_ref().and_then(|until| parse_date(until.as_bstr()));
            // only warn once end of life is within 6 months, so users are not nagged years in advance
            if parsed.is_some_and(|parsed| parsed <= add_months(now.naive_local(), 6)) {
                return Some(warning(BStr::new("critical-security")));
            }
        }

        None
    }

    fn get_versions_data(&mut self) -> anyhow::Result<PhpMixed> {
        if self.versions_data.is_none() {
            let protocol = if self.config.get_bool("disable-tls") {
                "http"
            } else {
                "https"
            };

            self.versions_data = Some(
                self.http_downloader
                    .get(
                        bformat!("{protocol}://getcomposer.org/versions"),
                        StreamContextOptions::new(),
                    )?
                    .decode_json()?,
            );
        }

        Ok(self.versions_data.clone().unwrap())
    }
}

/// PHP: `\DateTimeImmutable::createFromFormat('!Y-m-d', $date)`, in the timezone the result is
/// compared in.
fn parse_date(date: &BStr) -> Option<chrono::NaiveDateTime> {
    let matches = preg_match(php_regex!(r"{^(\d{4})-(\d{1,2})-(\d{1,2})$}D"), date)?;
    let part = |group| intval(&PhpMixed::string(matches.get(group).unwrap_or_default()));

    Some(date_with_overflow(part(1), part(2), part(3)).into())
}

/// PHP: `$date->modify("+$months months")`.
fn add_months(date: chrono::NaiveDateTime, months: i64) -> chrono::NaiveDateTime {
    date_with_overflow(
        date.year().into(),
        i64::from(date.month()) + months,
        date.day().into(),
    )
    .and_time(date.time())
}

/// The date PHP makes of a month or day out of range, which carries over: February 31st is March
/// 2nd or 3rd.
fn date_with_overflow(year: i64, month: i64, day: i64) -> chrono::NaiveDate {
    let months = year * 12 + month - 1;
    let first_of_month = chrono::NaiveDate::from_ymd_opt(
        months.div_euclid(12) as i32,
        months.rem_euclid(12) as u32 + 1,
        1,
    )
    .expect("a year of 4 digits is in range");
    first_of_month + chrono::Duration::days(day - 1)
}
