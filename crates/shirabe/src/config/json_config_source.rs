//! ref: composer/src/Composer/Config/JsonConfigSource.php sha1:893082ea5032e845ffcf166b4a0906f8685c786b

use crate::config::ConfigSourceInterface;
use crate::json::{JsonFile, JsonManipulator, JsonValidationException};
use crate::policy::is_empty_array;
use crate::util::Filesystem;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, PHP_EOL, PhpMixed, RuntimeException, ToPhpString, array_is_list, bformat, chmod,
    explode, file_get_contents, implode, is_array, is_writable, path_to_bytes, php_regex, php_str,
    preg_is_match, strpos,
};

/// JSON Configuration Source
#[derive(Debug)]
pub struct JsonConfigSource {
    file: std::rc::Rc<JsonFile>,
    auth_config: bool,
}

impl JsonConfigSource {
    pub fn new(file: std::rc::Rc<JsonFile>, auth_config: bool) -> Self {
        Self { file, auth_config }
    }

    fn manipulate_json(
        &self,
        clean: impl FnOnce(&mut JsonManipulator) -> anyhow::Result<bool>,
        fallback: impl FnOnce(&mut PhpMixed) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let contents;
        if self.file.exists() {
            if !is_writable(self.file.get_path()) {
                return Err(RuntimeException::new(bformat!(
                    "The file \"{}\" is not writable.",
                    self.file.get_path()
                ))
                .into());
            }

            if !Filesystem::is_readable(self.file.get_path()) {
                return Err(RuntimeException::new(bformat!(
                    "The file \"{}\" is not readable.",
                    self.file.get_path()
                ))
                .into());
            }

            contents = file_get_contents(self.file.get_path()).unwrap_or_default();
        } else if self.auth_config {
            contents = b"{\n}\n".to_vec();
        } else {
            contents = b"{\n    \"config\": {\n    }\n}\n".to_vec();
        }

        let mut manipulator = JsonManipulator::new(&contents)?;

        let new_file = !self.file.exists();

        // try to update cleanly
        let manipulator_result: bool = clean(&mut manipulator)?;
        if manipulator_result {
            Filesystem::safe_file_put_contents(self.file.get_path(), manipulator.get_contents());
        } else {
            // on failed clean update, call the fallback and rewrite the whole file
            let mut config = self.file.read()?;
            fallback(&mut config)?;
            // avoid ending up with arrays for keys that should be objects
            // (apply bottom-up so parent coercion to stdClass doesn't hide deeper sub-keys)
            if let PhpMixed::Array(map) = &mut config
                && let Some(PhpMixed::Array(cfg_map)) = map.get_mut(B("config"))
                && let Some(policy) = cfg_map.get_mut(B("policy"))
                && is_array(policy)
            {
                let list_values: Vec<&mut PhpMixed> = match policy {
                    PhpMixed::Array(policy_map) => policy_map.values_mut().collect(),
                    PhpMixed::List(policy_list) => policy_list.iter_mut().collect(),
                    _ => unreachable!("is_array() holds"),
                };
                for list_value in list_values {
                    if is_empty_array(list_value) {
                        *list_value = PhpMixed::Object(IndexMap::new());
                    }
                }
                if is_empty_array(policy) {
                    *policy = PhpMixed::Object(IndexMap::new());
                }
            }
            for prop in [
                "platform",
                "http-basic",
                "bearer",
                "gitlab-token",
                "gitlab-oauth",
                "github-oauth",
                "custom-headers",
                "forgejo-token",
                "preferred-install",
            ] {
                if let PhpMixed::Array(map) = &mut config
                    && let Some(cfg) = map.get_mut(B("config"))
                    && let PhpMixed::Array(cfg_map) = cfg
                    && let Some(PhpMixed::Array(inner_map)) = cfg_map.get(B(prop))
                    && inner_map.is_empty()
                {
                    cfg_map.insert(prop.to_php_string(), PhpMixed::Object(IndexMap::new()));
                }
            }
            for prop in ["psr-0", "psr-4"] {
                if let PhpMixed::Array(map) = &mut config {
                    if let Some(autoload) = map.get_mut(B("autoload"))
                        && let PhpMixed::Array(autoload_map) = autoload
                        && let Some(PhpMixed::Array(inner_map)) = autoload_map.get(B(prop))
                        && inner_map.is_empty()
                    {
                        autoload_map
                            .insert(prop.to_php_string(), PhpMixed::Object(IndexMap::new()));
                    }
                    if let Some(autoload_dev) = map.get_mut(B("autoload-dev"))
                        && let PhpMixed::Array(autoload_dev_map) = autoload_dev
                        && let Some(PhpMixed::Array(inner_map)) = autoload_dev_map.get(B(prop))
                        && inner_map.is_empty()
                    {
                        autoload_dev_map
                            .insert(prop.to_php_string(), PhpMixed::Object(IndexMap::new()));
                    }
                }
            }
            for prop in [
                "require",
                "require-dev",
                "conflict",
                "provide",
                "replace",
                "suggest",
                "config",
                "autoload",
                "autoload-dev",
                "scripts",
                "scripts-descriptions",
                "scripts-aliases",
                "support",
            ] {
                if let PhpMixed::Array(map) = &mut config
                    && let Some(PhpMixed::Array(inner)) = map.get(B(prop))
                    && inner.is_empty()
                {
                    // PHP: $config[$prop] = new \stdClass;
                    map.insert(prop.to_php_string(), PhpMixed::Object(IndexMap::new()));
                }
            }
            self.file.write(config)?;
        }

        match self.file.validate_schema(JsonFile::LAX_SCHEMA, None) {
            Ok(_) => {}
            Err(e) => {
                let Some(jve) = e.catch::<JsonValidationException>() else {
                    return Err(e);
                };
                // restore contents to the original state
                Filesystem::safe_file_put_contents(self.file.get_path(), &contents);
                let message = bformat!(
                    "Failed to update composer.json with a valid format, reverting to the original content. Please report an issue to us with details (command you run and a copy of your composer.json). {PHP_EOL}{}",
                    implode(PHP_EOL, jve.get_errors())
                );
                return Err(RuntimeException::with_code_and_previous(
                    message,
                    0,
                    Some(std::sync::Arc::new(e)),
                )
                .into());
            }
        }

        if new_file {
            let path = self.file.get_path().to_path_buf();
            chmod(&path, 0o600);
        }

        Ok(())
    }

    /// PHP:
    /// ```php
    /// if (!array_is_list($config['repositories'] ?? [])) { convert the keyed map to a list }
    /// ```
    fn normalize_repositories_to_list(root: &mut IndexMap<BString, PhpMixed>) {
        let map = match root.get(B("repositories")) {
            Some(PhpMixed::Array(m)) if !m.is_empty() => m.clone(),
            _ => return,
        };
        let mut list: Vec<PhpMixed> = Vec::new();
        for (repository_index, repository) in map {
            match &repository {
                PhpMixed::Array(repo_map) => {
                    let mut entry = repo_map.clone();
                    if !entry.contains_key(B("name")) {
                        let mut with_name = IndexMap::new();
                        with_name.insert("name".into(), PhpMixed::String(repository_index.clone()));
                        for (k, v) in entry {
                            with_name.insert(k, v);
                        }
                        entry = with_name;
                    }
                    list.push(PhpMixed::Array(entry));
                }
                _ => {
                    let mut single = IndexMap::new();
                    single.insert(repository_index.clone(), repository.clone());
                    list.push(PhpMixed::Array(single));
                }
            }
        }
        root.insert("repositories".into(), PhpMixed::List(list));
    }

    /// PHP:
    /// ```php
    /// $config['repositories'] = array_values(
    ///     array_filter(
    ///         $config['repositories'] ?? [],
    ///         fn($val) => !isset($val['name']) || $val['name'] !== $name || $val !== [$name => false],
    ///     ),
    /// );
    /// ```
    fn dedupe_repositories_by_name(root: &mut IndexMap<BString, PhpMixed>, name: &BStr) {
        let items: Vec<PhpMixed> = match root.get(B("repositories")) {
            Some(PhpMixed::List(items)) => items.clone(),
            Some(PhpMixed::Array(map)) => map.values().cloned().collect(),
            _ => return,
        };
        let filtered: Vec<PhpMixed> = items
            .into_iter()
            .filter(|val| {
                let name_set = val.get("name").is_some();
                let name_eq = val.get("name").and_then(|v| v.as_string()) == Some(name);
                let is_repo_false = matches!(val, PhpMixed::Array(m)
                    if m.len() == 1 && matches!(m.get(name), Some(PhpMixed::Bool(false))));
                !name_set || !name_eq || !is_repo_false
            })
            .collect();
        root.insert("repositories".into(), PhpMixed::List(filtered));
    }

    /// Set a value at a nested key path, creating intermediate maps as needed.
    /// Mirrors JsonManipulator's key handling: extra/scripts nest at most two levels deep, the rest stays a literal dotted key
    fn split_property_key(key: &BStr) -> Vec<BString> {
        let (main_node, name) = key.split_once_str(".").unwrap();
        let mut bits = vec![BString::from(main_node)];
        if main_node == b"extra" || main_node == b"scripts" {
            bits.extend(name.splitn_str(2, ".").map(BString::from));
        } else {
            bits.push(BString::from(name));
        }

        bits
    }

    /// Takes the entries of an array, with the keys PHP has for them.
    fn take_entries(array: &mut PhpMixed) -> IndexMap<BString, PhpMixed> {
        match std::mem::replace(array, PhpMixed::Null) {
            PhpMixed::Array(map) => map,
            PhpMixed::List(list) => list
                .into_iter()
                .enumerate()
                .map(|(i, value)| (bformat!("{i}"), value))
                .collect(),
            _ => IndexMap::new(),
        }
    }

    fn set_property(array: &mut PhpMixed, bits: &[BString], last: BString, value: PhpMixed) {
        let mut entries = Self::take_entries(array);
        match bits.split_first() {
            None => {
                entries.insert(last, value);
            }
            Some((bit, bits)) => {
                let child = entries.entry(bit.clone()).or_insert(PhpMixed::Null);
                Self::set_property(child, bits, last, value);
            }
        }
        *array = PhpMixed::Array(entries);
        if array_is_list(array) {
            *array = PhpMixed::List(Self::take_entries(array).into_values().collect());
        }
    }

    fn unset_property(array: &mut PhpMixed, bits: &[BString], last: &BStr) {
        if !is_array(array) {
            return;
        }
        if let Some((bit, bits)) = bits.split_first() {
            if let Some(child) = array.as_array_mut().and_then(|map| map.get_mut(bit)) {
                Self::unset_property(child, bits, last);
            }
            return;
        }

        let was_list = array_is_list(array);
        let mut entries = Self::take_entries(array);
        entries.shift_remove(last);
        // keep lists as lists and emptied objects as objects, as JsonManipulator does
        *array = if was_list {
            PhpMixed::List(entries.into_values().collect())
        } else if entries.is_empty() {
            PhpMixed::Object(entries)
        } else {
            PhpMixed::Array(entries)
        };
    }

    fn set_nested(root: &mut IndexMap<BString, PhpMixed>, path: &[&BStr], value: PhpMixed) {
        let (last, heads) = path.split_last().unwrap();
        let mut cursor = root;
        for seg in heads {
            let entry = cursor
                .entry(BString::from(*seg))
                .or_insert_with(|| PhpMixed::Array(IndexMap::new()));
            if !matches!(entry, PhpMixed::Array(_)) {
                *entry = PhpMixed::Array(IndexMap::new());
            }
            cursor = match entry {
                PhpMixed::Array(m) => m,
                _ => unreachable!(),
            };
        }
        cursor.insert(BString::from(*last), value);
    }

    /// Unset a value at a nested key path; a no-op if the path is absent.
    fn unset_nested(root: &mut IndexMap<BString, PhpMixed>, path: &[&BStr]) {
        let (last, heads) = path.split_last().unwrap();
        let mut cursor = root;
        for seg in heads {
            cursor = match cursor.get_mut(*seg) {
                Some(PhpMixed::Array(m)) => m,
                _ => return,
            };
        }
        cursor.shift_remove(*last);
    }

    /// The array behind a value that `is_array()` holds, for writing to it by key. A list
    /// becomes a map keyed by its indices, as PHP's array does once a string key is set on it.
    fn as_php_array_mut(value: &mut PhpMixed) -> &mut IndexMap<BString, PhpMixed> {
        if let PhpMixed::List(list) = value {
            let map = std::mem::take(list)
                .into_iter()
                .enumerate()
                .map(|(i, v)| (bformat!("{i}"), v))
                .collect();
            *value = PhpMixed::Array(map);
        }
        match value {
            PhpMixed::Array(map) => map,
            _ => unreachable!("is_array() holds"),
        }
    }

    fn is_auth_config_key(key: &BStr) -> bool {
        const PREFIXES: &[&BStr] = &[
            php_str(b"bitbucket-oauth."),
            php_str(b"github-oauth."),
            php_str(b"gitlab-oauth."),
            php_str(b"gitlab-token."),
            php_str(b"bearer."),
            php_str(b"http-basic."),
            php_str(b"custom-headers."),
            php_str(b"forgejo-token."),
            php_str(b"platform."),
        ];
        PREFIXES.iter().any(|p| key.starts_with(p.as_bytes()))
    }
}

impl ConfigSourceInterface for JsonConfigSource {
    fn get_name(&self) -> anyhow::Result<BString> {
        Ok(path_to_bytes(self.file.get_path()).into())
    }

    fn add_repository(&self, name: &BStr, config: PhpMixed, append: bool) -> anyhow::Result<()> {
        let config_cloned = config.clone();
        self.manipulate_json(
            move |m| m.add_repository(name, config_cloned, append),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                Self::normalize_repositories_to_list(root);

                if matches!(config, PhpMixed::Bool(false)) {
                    if let Some(PhpMixed::List(list)) = root.get_mut(B("repositories")) {
                        for repository in list.iter_mut() {
                            if repository.get("name").and_then(|v| v.as_string()) == Some(name) {
                                let mut replaced = IndexMap::new();
                                replaced.insert(BString::from(name), PhpMixed::Bool(false));
                                *repository = PhpMixed::Array(replaced);
                                return Ok(());
                            }
                            if let PhpMixed::Array(m) = &*repository
                                && m.len() == 1
                                && matches!(m.get(name), Some(PhpMixed::Bool(false)))
                            {
                                return Ok(());
                            }
                        }
                    } else {
                        root.insert("repositories".into(), PhpMixed::List(Vec::new()));
                    }
                    let mut entry = IndexMap::new();
                    entry.insert(BString::from(name), PhpMixed::Bool(false));
                    if let Some(PhpMixed::List(list)) = root.get_mut(B("repositories")) {
                        list.push(PhpMixed::Array(entry));
                    }
                    return Ok(());
                }

                let mut repo_config = config;
                if let PhpMixed::Array(rc) = &repo_config
                    && !name.is_empty()
                    && !rc.contains_key(B("name"))
                {
                    let mut with_name = IndexMap::new();
                    with_name.insert("name".into(), PhpMixed::string(name));
                    for (k, v) in rc.clone() {
                        with_name.insert(k, v);
                    }
                    repo_config = PhpMixed::Array(with_name);
                }

                Self::dedupe_repositories_by_name(root, name);

                if !matches!(root.get(B("repositories")), Some(PhpMixed::List(_))) {
                    root.insert("repositories".into(), PhpMixed::List(Vec::new()));
                }
                if let Some(PhpMixed::List(list)) = root.get_mut(B("repositories")) {
                    if append {
                        list.push(repo_config);
                    } else {
                        list.insert(0, repo_config);
                    }
                }
                Ok(())
            },
        )
    }

    fn insert_repository(
        &self,
        name: &BStr,
        config: PhpMixed,
        reference_name: &BStr,
        offset: i64,
    ) -> anyhow::Result<()> {
        let config_cloned = config.clone();
        self.manipulate_json(
            move |m| m.insert_repository(name, config_cloned, reference_name, offset),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                Self::normalize_repositories_to_list(root);
                Self::dedupe_repositories_by_name(root, name);

                let mut index_to_insert: Option<usize> = None;
                if let Some(PhpMixed::List(list)) = root.get(B("repositories")) {
                    for (i, repository) in list.iter().enumerate() {
                        if repository.get("name").and_then(|v| v.as_string())
                            == Some(reference_name)
                        {
                            index_to_insert = Some(i);
                            break;
                        }
                        if let PhpMixed::Array(m) = repository
                            && m.len() == 1
                            && matches!(m.get(reference_name), Some(PhpMixed::Bool(false)))
                        {
                            index_to_insert = Some(i);
                            break;
                        }
                    }
                }
                let Some(index_to_insert) = index_to_insert else {
                    return Err(RuntimeException::new(bformat!(
                        "The referenced repository \"{reference_name}\" does not exist."
                    ))
                    .into());
                };

                let mut repo_config = config;
                if let PhpMixed::Array(rc) = &repo_config
                    && !name.is_empty()
                    && !rc.contains_key(B("name"))
                {
                    let mut with_name = IndexMap::new();
                    with_name.insert("name".into(), PhpMixed::string(name));
                    for (k, v) in rc.clone() {
                        with_name.insert(k, v);
                    }
                    repo_config = PhpMixed::Array(with_name);
                }

                if let Some(PhpMixed::List(list)) = root.get_mut(B("repositories")) {
                    let raw = index_to_insert as i64 + offset;
                    let pos = if raw < 0 {
                        (list.len() as i64 + raw).max(0)
                    } else {
                        raw.min(list.len() as i64)
                    } as usize;
                    list.insert(pos, repo_config);
                }
                Ok(())
            },
        )
    }

    fn set_repository_url(&self, name: &BStr, url: &BStr) -> anyhow::Result<()> {
        self.manipulate_json(
            move |m| m.set_repository_url(name, url),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                match root.get_mut(B("repositories")) {
                    Some(PhpMixed::List(list)) => {
                        for repository in list.iter_mut() {
                            if repository.get("name").and_then(|v| v.as_string()) == Some(name) {
                                if let PhpMixed::Array(m) = repository {
                                    m.insert("url".into(), PhpMixed::string(url));
                                }
                                return Ok(());
                            }
                        }
                    }
                    Some(PhpMixed::Array(map)) => {
                        let mut target: Option<BString> = None;
                        for (index, repository) in map.iter() {
                            if index.as_bstr() == name
                                || repository.get("name").and_then(|v| v.as_string()) == Some(name)
                            {
                                target = Some(index.clone());
                                break;
                            }
                        }
                        if let Some(k) = target
                            && let Some(PhpMixed::Array(m)) = map.get_mut(&k)
                        {
                            m.insert("url".into(), PhpMixed::string(url));
                        }
                    }
                    _ => {}
                }
                Ok(())
            },
        )
    }

    fn remove_repository(&self, name: &BStr) -> anyhow::Result<()> {
        self.manipulate_json(
            move |m| m.remove_repository(name),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                let had_key = matches!(
                    root.get(B("repositories")),
                    Some(PhpMixed::Array(m)) if m.contains_key(name)
                );
                if had_key {
                    if let Some(PhpMixed::Array(m)) = root.get_mut(B("repositories")) {
                        m.shift_remove(name);
                    }
                } else {
                    Self::dedupe_repositories_by_name(root, name);
                }
                let is_empty = match root.get(B("repositories")) {
                    Some(PhpMixed::List(l)) => l.is_empty(),
                    Some(PhpMixed::Array(m)) => m.is_empty(),
                    _ => false,
                };
                if is_empty {
                    root.shift_remove(B("repositories"));
                }
                Ok(())
            },
        )
    }

    fn add_config_setting(&self, name: &BStr, value: PhpMixed) -> anyhow::Result<()> {
        let auth_config = self.auth_config;
        let value_cloned = value.clone();
        self.manipulate_json(
            // override manipulator method for auth config files
            move |m| {
                if auth_config {
                    let parts = explode(".", name);
                    m.add_sub_node(
                        parts.first().map(|p| p.as_slice()).unwrap_or(b""),
                        parts.get(1).map(|p| p.as_slice()).unwrap_or(b""),
                        value_cloned,
                        false,
                    )
                } else {
                    m.add_config_setting(name, value_cloned)
                }
            },
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                if Self::is_auth_config_key(name) {
                    let mut it = name.splitn_str(2, ".");
                    let key = BStr::new(it.next().unwrap_or_default());
                    let host = BStr::new(it.next().unwrap_or_default());
                    if auth_config {
                        Self::set_nested(root, &[key, host], value);
                    } else {
                        Self::set_nested(root, &["config".into(), key, host], value);
                    }
                } else if strpos(name, "policy.") == Some(0) {
                    let config = root
                        .entry(BString::from("config"))
                        .or_insert(PhpMixed::Null);
                    if !is_array(config) {
                        *config = PhpMixed::Array(IndexMap::new());
                    }

                    let mut bits = explode(".", name);
                    let last = bits.pop().expect("explode() returns at least one element");
                    let mut arr = Self::as_php_array_mut(config);
                    for bit in &bits {
                        let entry = arr.entry(bit.clone()).or_insert(PhpMixed::Null);
                        if !is_array(entry) {
                            *entry = PhpMixed::Array(IndexMap::new());
                        }
                        arr = Self::as_php_array_mut(entry);
                    }
                    arr.insert(last, value);
                } else {
                    Self::set_nested(root, &["config".into(), name], value);
                }
                Ok(())
            },
        )
    }

    fn remove_config_setting(&self, name: &BStr) -> anyhow::Result<()> {
        let auth_config = self.auth_config;
        self.manipulate_json(
            // override manipulator method for auth config files
            move |m| {
                if auth_config {
                    let parts = explode(".", name);
                    m.remove_sub_node(
                        parts.first().map(|p| p.as_slice()).unwrap_or(b""),
                        parts.get(1).map(|p| p.as_slice()).unwrap_or(b""),
                    )
                } else {
                    m.remove_config_setting(name)
                }
            },
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                if Self::is_auth_config_key(name) {
                    let mut it = name.splitn_str(2, ".");
                    let key = BStr::new(it.next().unwrap_or_default());
                    let host = BStr::new(it.next().unwrap_or_default());
                    if auth_config {
                        Self::unset_nested(root, &[key, host]);
                    } else {
                        Self::unset_nested(root, &["config".into(), key, host]);
                    }
                } else if strpos(name, "policy.") == Some(0) {
                    let Some(config) = root.get_mut(B("config")).filter(|config| is_array(config))
                    else {
                        return Ok(());
                    };
                    let mut bits = explode(".", name);
                    let last = bits.pop().expect("explode() returns at least one element");
                    let mut arr = config;
                    for bit in &bits {
                        match arr {
                            PhpMixed::Array(map) => match map.get_mut(bit) {
                                Some(entry) if is_array(entry) => arr = entry,
                                _ => return Ok(()),
                            },
                            _ => return Ok(()),
                        }
                    }
                    if let PhpMixed::Array(map) = arr {
                        map.shift_remove(&last);
                    }

                    // cascade: drop now-empty ancestors within the policy subtree (stops before config itself)
                    while let Some(leaf_key) = bits.pop() {
                        let mut parent = root.get_mut(B("config"));
                        for bit in &bits {
                            parent = match parent {
                                Some(PhpMixed::Array(map)) => map.get_mut(bit),
                                _ => None,
                            };
                            if parent.as_deref().is_none_or(PhpMixed::is_null) {
                                return Ok(());
                            }
                        }
                        match parent {
                            Some(PhpMixed::Array(map))
                                if map.get(&leaf_key).is_some_and(is_empty_array) =>
                            {
                                map.shift_remove(&leaf_key);
                            }
                            _ => break,
                        }
                    }
                } else {
                    Self::unset_nested(root, &["config".into(), name]);
                }
                Ok(())
            },
        )
    }

    fn add_property(&self, name: &BStr, value: PhpMixed) -> anyhow::Result<()> {
        let value_cloned = value.clone();
        self.manipulate_json(
            move |m| m.add_property(name, value_cloned),
            move |cfg| {
                if preg_is_match(php_regex!(r"{^(suggest|extra|scripts)\.}"), name) {
                    let mut bits = Self::split_property_key(name);
                    let last = bits.pop().unwrap();
                    Self::set_property(cfg, &bits, last, value);
                } else if let Some(root) = cfg.as_array_mut() {
                    root.insert(BString::from(name), value);
                }
                Ok(())
            },
        )
    }

    fn remove_property(&self, name: &BStr) -> anyhow::Result<()> {
        self.manipulate_json(
            move |m| m.remove_property(name),
            move |cfg| {
                if preg_is_match(
                    php_regex!(r"{^(suggest|extra|scripts|autoload|autoload-dev)\.}"),
                    name,
                ) {
                    let mut bits = Self::split_property_key(name);
                    let last = bits.pop().unwrap();
                    Self::unset_property(cfg, &bits, last.as_bstr());
                } else if let Some(root) = cfg.as_array_mut() {
                    root.shift_remove(name);
                }
                Ok(())
            },
        )
    }

    fn add_link(&self, r#type: &BStr, name: &BStr, value: &BStr) -> anyhow::Result<()> {
        self.manipulate_json(
            move |m| m.add_link(r#type, name, value, false),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                Self::set_nested(root, &[r#type, name], PhpMixed::string(value));
                Ok(())
            },
        )
    }

    fn remove_link(&self, r#type: &BStr, name: &BStr) -> anyhow::Result<()> {
        self.manipulate_json(
            move |m| m.remove_sub_node(r#type, name),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                Self::unset_nested(root, &[r#type, name]);
                Ok(())
            },
        )?;
        self.manipulate_json(
            move |m| m.remove_main_key_if_empty(r#type),
            move |cfg| {
                let Some(root) = cfg.as_array_mut() else {
                    return Ok(());
                };
                let empty = match root.get(r#type) {
                    Some(PhpMixed::Array(m)) => m.is_empty(),
                    Some(PhpMixed::List(l)) => l.is_empty(),
                    _ => false,
                };
                if empty {
                    root.shift_remove(r#type);
                }
                Ok(())
            },
        )
    }
}
