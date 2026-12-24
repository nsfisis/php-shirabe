//! ref: composer/tests/Composer/Test/DependencyResolver/RuleWatchChainTest.php sha1:6cd9264fd4bbe16c82dd9cea70fc1002c2bbb7ad

use shirabe::dependency_resolver::{
    GenericRule, RULE_LEARNED, ReasonData, Rule, RuleWatchChain, RuleWatchNode,
};

/// A chain of `size` nodes, along with the nodes in order.
fn create_chain(
    size: i64,
) -> (
    RuleWatchChain,
    Vec<std::rc::Rc<std::cell::RefCell<RuleWatchNode>>>,
) {
    let mut chain = RuleWatchChain::new();
    let mut nodes = Vec::new();
    for i in 0..size {
        let rule = Rule::Generic(GenericRule::new(
            vec![i + 1],
            RULE_LEARNED,
            ReasonData::Int(0),
        ));
        let node = std::rc::Rc::new(std::cell::RefCell::new(RuleWatchNode::new(
            std::rc::Rc::new(std::cell::RefCell::new(rule)),
        )));
        nodes.push(node.clone());
        chain.push(node);
    }

    (chain, nodes)
}

#[test]
fn test_remove_preserves_iterator_position() {
    for (name, size, offset, remaining, key, current) in [
        ("only element", 1, 0, 0, 0, None),
        ("head", 4, 0, 3, 0, Some(1)),
        ("middle", 4, 1, 3, 1, Some(2)),
        ("before tail", 4, 2, 3, 2, Some(3)),
        ("tail", 4, 3, 3, 3, None),
    ] {
        let (mut chain, nodes) = create_chain(size);
        chain.seek(offset);

        chain.remove();

        assert_eq!(remaining, chain.count(), "{name}");
        assert_eq!(key, chain.key(), "{name}");
        assert_eq!(current.is_some(), chain.valid(), "{name}");
        match (current, chain.current()) {
            (Some(expected), Some(node)) => {
                assert!(std::rc::Rc::ptr_eq(&nodes[expected], node), "{name}");
            }
            (expected, node) => assert!(expected.is_none() && node.is_none(), "{name}"),
        }
    }
}

#[test]
fn test_remove_consecutive_nodes_after_retained_prefix() {
    let (mut chain, nodes) = create_chain(5);
    chain.seek(1);

    for node in &nodes[1..5] {
        assert!(std::rc::Rc::ptr_eq(node, chain.current().unwrap()));
        assert_eq!(1, chain.key());
        chain.remove();
    }

    assert_eq!(1, chain.count());
    assert!(!chain.valid());
    chain.rewind();
    assert!(std::rc::Rc::ptr_eq(&nodes[0], chain.current().unwrap()));
}
