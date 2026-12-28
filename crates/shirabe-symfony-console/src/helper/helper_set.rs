//! ref: composer/vendor/symfony/console/Helper/HelperSet.php sha1:42581141559106863690d91c4ed00ce6a968be6a

use crate::exception::InvalidArgumentException;
use crate::helper::{
    DebugFormatterHelper, FormatterHelper, HelperInterface, ProcessHelper, QuestionHelper,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::bformat;

/// HelperSet represents a set of helpers to be used with a command.
#[derive(Debug)]
pub struct HelperSet {
    helpers: IndexMap<BString, std::rc::Rc<std::cell::RefCell<dyn HelperInterface>>>,
}

impl HelperSet {
    /// Each entry pairs an optional alias with a helper; PHP's integer-keyed entries of
    /// `$helpers` are the ones without an alias.
    pub fn new(
        helpers: Vec<(
            Option<BString>,
            std::rc::Rc<std::cell::RefCell<dyn HelperInterface>>,
        )>,
    ) -> std::rc::Rc<std::cell::RefCell<HelperSet>> {
        let this = std::rc::Rc::new(std::cell::RefCell::new(HelperSet {
            helpers: IndexMap::new(),
        }));
        for (alias, helper) in helpers {
            HelperSet::set(&this, helper, alias.as_ref().map(|alias| alias.as_ref()));
        }

        this
    }

    pub fn set(
        this: &std::rc::Rc<std::cell::RefCell<HelperSet>>,
        helper: std::rc::Rc<std::cell::RefCell<dyn HelperInterface>>,
        alias: Option<&BStr>,
    ) {
        {
            let name = helper.borrow().get_name();
            let mut helper_set = this.borrow_mut();
            helper_set.helpers.insert(name, helper.clone());
            if let Some(alias) = alias {
                helper_set.helpers.insert(alias.into(), helper.clone());
            }
        }

        helper.borrow_mut().set_helper_set(Some(this.clone()));
    }

    /// Returns true if the helper if defined.
    pub fn has(&self, name: &BStr) -> bool {
        self.helpers.contains_key(name)
    }

    /// Gets a helper value.
    pub fn get(
        &self,
        name: &BStr,
    ) -> anyhow::Result<std::rc::Rc<std::cell::RefCell<dyn HelperInterface>>> {
        if !self.has(name) {
            anyhow::bail!(InvalidArgumentException::new(bformat!(
                "The helper \"{name}\" is not defined."
            )));
        }

        Ok(self.helpers[name].clone())
    }

    pub fn get_iterator(
        &self,
    ) -> &IndexMap<BString, std::rc::Rc<std::cell::RefCell<dyn HelperInterface>>> {
        &self.helpers
    }

    /// `get('formatter')` as the concrete class the callers rely on.
    pub fn get_formatter(&self) -> std::rc::Rc<std::cell::RefCell<FormatterHelper>> {
        self.get_typed(BStr::new("formatter"))
    }

    /// `get('debug_formatter')` as the concrete class the callers rely on.
    pub fn get_debug_formatter(&self) -> std::rc::Rc<std::cell::RefCell<DebugFormatterHelper>> {
        self.get_typed(BStr::new("debug_formatter"))
    }

    /// `get('process')` as the concrete class the callers rely on.
    pub fn get_process(&self) -> std::rc::Rc<std::cell::RefCell<ProcessHelper>> {
        self.get_typed(BStr::new("process"))
    }

    /// `get('question')` as the concrete class the callers rely on.
    pub fn get_question(&self) -> std::rc::Rc<std::cell::RefCell<QuestionHelper>> {
        self.get_typed(BStr::new("question"))
    }

    /// Every helper in this set is registered by Rust code (a plugin command runs in the PHP
    /// worker and resolves helpers against that process's own helper set), so a missing name or
    /// a helper of another class under a built-in name is a programming error.
    pub fn get_typed<T: HelperInterface + 'static>(
        &self,
        name: &BStr,
    ) -> std::rc::Rc<std::cell::RefCell<T>> {
        let Some(helper) = self.helpers.get(name).cloned() else {
            panic!("The helper {name:?} is not defined.");
        };
        if !helper.borrow().as_any().is::<T>() {
            panic!(
                "The helper {name:?} is not a {}.",
                std::any::type_name::<T>()
            );
        }
        let ptr = std::rc::Rc::into_raw(helper) as *const std::cell::RefCell<T>;
        // SAFETY: `is::<T>()` proved the value is `T`, and the `dyn HelperInterface` handle was
        // unsize-coerced from an `Rc<RefCell<T>>`, so the allocation is an `RcBox<RefCell<T>>`.
        unsafe { std::rc::Rc::from_raw(ptr) }
    }
}
