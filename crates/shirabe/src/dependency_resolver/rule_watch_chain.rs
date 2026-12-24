//! ref: composer/src/Composer/DependencyResolver/RuleWatchChain.php sha1:318367c2621229ed896822635a7c8a78ebd5c7a9

use crate::dependency_resolver::RuleWatchNode;

/// An extension of SplDoublyLinkedList with seek and removal of current element.
#[derive(Debug)]
pub struct RuleWatchChain {
    data: Vec<std::rc::Rc<std::cell::RefCell<RuleWatchNode>>>,
    current_offset: usize,
}

impl Default for RuleWatchChain {
    fn default() -> Self {
        Self::new()
    }
}

impl RuleWatchChain {
    pub fn new() -> Self {
        Self {
            data: Vec::new(),
            current_offset: 0,
        }
    }

    pub fn rewind(&mut self) {
        self.current_offset = 0;
    }

    pub(crate) fn next(&mut self) {
        self.current_offset += 1;
    }

    fn prev(&mut self) {
        self.current_offset -= 1;
    }

    pub fn valid(&self) -> bool {
        self.current_offset < self.data.len()
    }

    pub fn current(&self) -> Option<&std::rc::Rc<std::cell::RefCell<RuleWatchNode>>> {
        self.data.get(self.current_offset)
    }

    pub fn count(&self) -> usize {
        self.data.len()
    }

    pub fn push(&mut self, node: std::rc::Rc<std::cell::RefCell<RuleWatchNode>>) {
        self.data.push(node);
    }

    pub(crate) fn unshift(&mut self, node: std::rc::Rc<std::cell::RefCell<RuleWatchNode>>) {
        self.data.insert(0, node);
    }

    pub fn key(&self) -> usize {
        self.current_offset
    }

    fn offset_unset(&mut self, offset: usize) {
        self.data.remove(offset);
    }

    /// Moves the internal iterator to the specified offset.
    pub fn seek(&mut self, offset: usize) {
        self.rewind();
        for _ in 0..offset {
            self.next();
        }
    }

    /// Removes the current element from the list.
    ///
    /// The iterator is moved to the previous element before deleting, then advanced to the
    /// following element.
    pub fn remove(&mut self) {
        let offset = self.key();
        if offset == 0 {
            self.offset_unset(0);
            self.rewind();

            return;
        }

        self.prev();
        self.offset_unset(offset);
        self.next();
    }
}
