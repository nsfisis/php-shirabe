//! ref: composer/src/Composer/DependencyResolver/Solver.php sha1:1e6de7baf302f3909ea6f6128bf17aed9545f111

use crate::dependency_resolver::{
    Decisions, GenericRule, LockTransaction, PolicyInterface, PolicyRemovalReason, Pool, Problem,
    Request, Rule, RuleSet, RuleSetGenerator, RuleWatchGraph, RuleWatchNode, SolverBugException,
    SolverProblemsException, rule,
};
use crate::filter::platform_requirement_filter::{
    IgnoreListPlatformRequirementFilter, PlatformRequirementFilterFactory,
    PlatformRequirementFilterInterface,
};
use crate::io::{DEBUG, IOInterface, IOInterfaceWrite, VERBOSE};
use crate::package::BasePackageHandle;
use bstr::ByteSlice as _;
use indexmap::IndexMap;
use shirabe_php_shim::{
    PhpMixed, ToPhpString, array_shift, array_unshift, bformat, microtime, spl_object_id, sprintf,
};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct Solver {
    policy: std::rc::Rc<dyn PolicyInterface>,
    pool: std::rc::Rc<std::cell::RefCell<Pool>>,

    rules: RuleSet,

    watch_graph: RuleWatchGraph,
    decisions: Decisions,
    fixed_map: IndexMap<i64, BasePackageHandle>,

    propagate_index: i64,
    /// Pairs of `(literals, level)` — PHP indexes into these with the BRANCH_* constants.
    branches: Vec<(Vec<i64>, i64)>,
    problems: Vec<Problem>,
    learned_pool: Vec<Vec<std::rc::Rc<std::cell::RefCell<Rule>>>>,
    learned_why: IndexMap<i64, i64>,

    pub test_flag_learned_positive_literal: bool,

    io: std::rc::Rc<dyn IOInterface>,
}

impl Solver {
    const BRANCH_LITERALS: usize = 0;
    const BRANCH_LEVEL: usize = 1;

    pub fn new(
        policy: std::rc::Rc<dyn PolicyInterface>,
        pool: std::rc::Rc<std::cell::RefCell<Pool>>,
        io: std::rc::Rc<dyn IOInterface>,
    ) -> Self {
        let decisions = Decisions::new(pool.clone());
        Self {
            policy,
            pool,
            rules: RuleSet::new(),
            watch_graph: RuleWatchGraph::new(),
            decisions,
            fixed_map: IndexMap::new(),
            propagate_index: 0,
            branches: Vec::new(),
            problems: Vec::new(),
            learned_pool: Vec::new(),
            learned_why: IndexMap::new(),
            test_flag_learned_positive_literal: false,
            io,
        }
    }

    pub fn get_rule_set_size(&self) -> i64 {
        self.rules.count()
    }

    pub fn get_pool(&self) -> std::rc::Rc<std::cell::RefCell<Pool>> {
        self.pool.clone()
    }

    // aka solver_makeruledecisions

    fn make_assertion_rule_decisions(&mut self) -> anyhow::Result<()> {
        let decision_start = (self.decisions.count() as i64) - 1;

        let rules_count = self.rules.count();
        let mut rule_index = 0_i64;
        while rule_index < rules_count {
            let rule = self.rules.rule_by_id(rule_index);

            if !rule.borrow().is_assertion() || rule.borrow().is_disabled() {
                rule_index += 1;
                continue;
            }

            let literals = rule.borrow().get_literals();
            let literal = literals[0];

            if !self.decisions.decided(literal) {
                self.decisions.decide(literal, 1, rule.clone());
                rule_index += 1;
                continue;
            }

            if self.decisions.satisfy(literal) {
                rule_index += 1;
                continue;
            }

            // found a conflict
            if RuleSet::TYPE_LEARNED == rule.borrow().get_type() {
                rule.borrow_mut().disable()?;
                rule_index += 1;
                continue;
            }

            let conflict = self.decisions.decision_rule(literal);

            if RuleSet::TYPE_PACKAGE == conflict.borrow().get_type() {
                let mut problem = Problem::new();

                problem.add_rule(rule.clone());
                problem.add_rule(conflict);
                rule.borrow_mut().disable()?;
                self.problems.push(problem);
                rule_index += 1;
                continue;
            }

            // conflict with another root require/fixed package
            let mut problem = Problem::new();
            problem.add_rule(rule.clone());
            problem.add_rule(conflict);

            // push all of our rules (can only be root require/fixed package rules)
            // asserting this literal on the problem stack
            let mut assert_iterator = self.rules.get_iterator_for(vec![RuleSet::TYPE_REQUEST]);
            while assert_iterator.valid() {
                let assert_rule = assert_iterator.current();
                if assert_rule.borrow().is_disabled() || !assert_rule.borrow().is_assertion() {
                    assert_iterator.next();
                    continue;
                }

                let assert_rule_literals = assert_rule.borrow().get_literals();
                let assert_rule_literal = assert_rule_literals[0];

                if literal.abs() != assert_rule_literal.abs() {
                    assert_iterator.next();
                    continue;
                }
                problem.add_rule(assert_rule.clone());
                assert_rule.borrow_mut().disable()?;
                assert_iterator.next();
            }
            self.problems.push(problem);

            self.decisions.reset_to_offset(decision_start);
            rule_index = -1;
            rule_index += 1;
        }
        Ok(())
    }

    fn setup_fixed_map(&mut self, request: &Request) {
        self.fixed_map = IndexMap::new();
        for (_, package) in request.get_fixed_packages() {
            self.fixed_map.insert(package.get_id(), package.clone());
        }
    }

    fn check_for_root_require_problems(
        &mut self,
        request: &Request,
        platform_requirement_filter: &dyn PlatformRequirementFilterInterface,
    ) -> anyhow::Result<()> {
        for (package_name, constraint) in request.get_requires().iter() {
            let mut filtered: Option<AnyConstraint> = None;
            let constraint_ref: &AnyConstraint = constraint;
            if platform_requirement_filter.is_ignored(package_name.as_bstr())? {
                continue;
            } else if let Some(ignore_filter) = platform_requirement_filter
                .as_any()
                .downcast_ref::<IgnoreListPlatformRequirementFilter>(
            ) {
                filtered = Some(ignore_filter.filter_constraint(
                    package_name.as_bstr(),
                    constraint.clone(),
                    true,
                )?);
            }

            let active_constraint: &AnyConstraint = filtered.as_ref().unwrap_or(constraint_ref);

            if self
                .pool
                .borrow_mut()
                .what_provides(package_name.as_bstr(), Some(active_constraint))
                .is_empty()
            {
                let mut problem = Problem::new();
                problem.add_rule(std::rc::Rc::new(std::cell::RefCell::new(Rule::Generic(
                    GenericRule::new(
                        Vec::new(),
                        rule::RULE_ROOT_REQUIRE,
                        rule::ReasonData::RootRequire {
                            package_name: package_name.clone(),
                            constraint: active_constraint.clone(),
                        },
                    ),
                ))));
                self.problems.push(problem);
            }
        }

        Ok(())
    }

    /// Surface a SolverProblemsException for locked packages the pool dropped
    /// via a policy filter list (typically the malware list at install time).
    ///
    /// Each emitted Problem carries a single GenericRule of type
    /// RULE_LOCKED_FILTER_LIST_REMOVED; Problem::getMissingLockedPackageReason
    /// renders neutral wording ("Package X 1.0 (in the lock file) was not
    /// loaded, because it was flagged as malware ..."). RuleSetGeneratorTest
    /// and ProblemTest lock the wiring in.
    pub(crate) fn check_for_filter_list_removed_locked_packages(&mut self, request: &Request) {
        for package in request.get_locked_packages() {
            if self
                .pool
                .borrow()
                .get_policy_removal_reason(
                    package.get_name().as_bstr(),
                    package.get_version().as_bstr(),
                )
                .is_none_or(|reason| reason.get_type() != PolicyRemovalReason::FILTER_LIST)
            {
                continue;
            }

            let mut problem = Problem::new();
            problem.add_rule(std::rc::Rc::new(std::cell::RefCell::new(Rule::Generic(
                GenericRule::new(
                    Vec::new(),
                    rule::RULE_LOCKED_FILTER_LIST_REMOVED,
                    rule::ReasonData::Fixed { package },
                ),
            ))));
            self.problems.push(problem);
        }
    }

    #[tracing::instrument(skip_all)]
    pub fn solve(
        &mut self,
        request: &Request,
        platform_requirement_filter: Option<std::rc::Rc<dyn PlatformRequirementFilterInterface>>,
    ) -> anyhow::Result<Result<LockTransaction, SolverProblemsException>> {
        let platform_requirement_filter = platform_requirement_filter
            .unwrap_or_else(|| PlatformRequirementFilterFactory::ignore_nothing());

        self.setup_fixed_map(request);

        self.io
            .write_error_with_verbosity("Generating rules", DEBUG);
        let mut rule_set_generator = RuleSetGenerator::new(self.policy.clone(), self.pool.clone());
        self.rules =
            rule_set_generator.get_rules_for(request, Some(platform_requirement_filter.clone()))?;
        drop(rule_set_generator);
        self.check_for_root_require_problems(request, platform_requirement_filter.as_ref())?;
        // Must run after RuleSetGenerator: the generator silently skips locked
        // packages whose pool entry was filter-list-removed, so this check is
        // what actually surfaces the resulting SolverProblem to the user.
        self.check_for_filter_list_removed_locked_packages(request);
        self.decisions = Decisions::new(self.pool.clone());
        self.watch_graph = RuleWatchGraph::new();

        let mut iterator = self.rules.get_iterator();
        while iterator.valid() {
            let rule = iterator.current();
            self.watch_graph
                .insert(std::rc::Rc::new(std::cell::RefCell::new(
                    RuleWatchNode::new(rule),
                )));
            iterator.next();
        }

        // make decisions based on root require/fix assertions
        self.make_assertion_rule_decisions()?;

        self.io
            .write_error_with_verbosity("Resolving dependencies through SAT", DEBUG);
        let before = microtime();
        self.run_sat()?;
        self.io.write_error_with_verbosity("", DEBUG);
        self.io.write_error_with_verbosity(
            sprintf(
                "Dependency resolution completed in %.3f seconds",
                &[PhpMixed::Float(microtime() - before)],
            ),
            VERBOSE,
        );

        if !self.problems.is_empty() {
            return Ok(Err(SolverProblemsException::new(
                std::mem::take(&mut self.problems),
                std::mem::take(&mut self.learned_pool),
            )));
        }

        // LockTransaction stores PackageInterfaceHandle maps; widen the request's BasePackageHandle
        // maps into them.
        let present_map = request.get_present_map(false)?.into_iter().collect();
        let unlockable_map = request.get_fixed_packages_map().into_iter().collect();
        Ok(Ok(LockTransaction::new(
            &self.pool.borrow(),
            present_map,
            unlockable_map,
            &self.decisions,
        )?))
    }

    /// Makes a decision and propagates it to all rules.
    ///
    /// Evaluates each term affected by the decision (linked through watches)
    /// If we find unit rules we make new decisions based on them
    ///
    /// Returns a `Rule` on conflict, otherwise `None`.
    fn propagate(&mut self, level: i64) -> Option<std::rc::Rc<std::cell::RefCell<Rule>>> {
        while self.decisions.valid_offset(self.propagate_index) {
            let decision = self
                .decisions
                .at_offset(self.propagate_index as usize)
                .clone();

            let conflict =
                self.watch_graph
                    .propagate_literal(decision.0, level, &mut self.decisions);

            self.propagate_index += 1;

            if conflict.is_some() {
                return conflict;
            }
        }

        None
    }

    /// Reverts a decision at the given level.
    fn revert(&mut self, level: i64) {
        while !self.decisions.is_empty() {
            let literal = self.decisions.last_literal();

            if self.decisions.undecided(literal) {
                break;
            }

            let decision_level = self.decisions.decision_level(literal);

            if decision_level <= level {
                break;
            }

            self.decisions.revert_last();
            self.propagate_index = self.decisions.count() as i64;
        }

        while !self.branches.is_empty() && self.branches[self.branches.len() - 1].1 >= level {
            // PHP: array_pop($this->branches)
            self.branches.pop();
        }
    }

    /// setpropagatelearn
    ///
    /// add free decision (a positive literal) to decision queue
    /// increase level and propagate decision
    /// return if no conflict.
    ///
    /// in conflict case, analyze conflict rule, add resulting
    /// rule to learnt rule set, make decision from learnt
    /// rule (always unit) and re-propagate.
    ///
    /// returns the new solver level or 0 if unsolvable
    fn set_propagate_learn(
        &mut self,
        level: i64,
        literal: i64,
        rule: std::rc::Rc<std::cell::RefCell<Rule>>,
    ) -> anyhow::Result<i64> {
        let mut level = level + 1;

        self.decisions.decide(literal, level, rule);

        loop {
            let rule = self.propagate(level);

            let rule = match rule {
                None => break,
                Some(r) => r,
            };

            if level == 1 {
                self.analyze_unsolvable(rule);

                return Ok(0);
            }

            // conflict
            let (learn_literal, new_level, new_rule, why) = self.analyze(level, rule)?;

            if new_level <= 0 || new_level >= level {
                return Err(SolverBugException::new(bformat!(
                    "Trying to revert to invalid level {new_level} from level {level}."
                ))
                .into());
            }

            level = new_level;

            self.revert(level);

            // The same learned rule instance is shared between RuleSet,
            // RuleWatchGraph, and Decisions (PHP shares one object).
            let new_rule = std::rc::Rc::new(std::cell::RefCell::new(Rule::Generic(new_rule)));
            self.rules.add(new_rule.clone(), RuleSet::TYPE_LEARNED)?;

            self.learned_why
                .insert(spl_object_id(new_rule.clone()), why);

            let rule_node = std::rc::Rc::new(std::cell::RefCell::new(RuleWatchNode::new(
                new_rule.clone(),
            )));
            rule_node.borrow_mut().watch2_on_highest(&self.decisions);
            self.watch_graph.insert(rule_node);

            self.decisions.decide(learn_literal, level, new_rule);
        }

        Ok(level)
    }

    fn select_and_install(
        &mut self,
        level: i64,
        decision_queue: Vec<i64>,
        rule: std::rc::Rc<std::cell::RefCell<Rule>>,
    ) -> anyhow::Result<i64> {
        // choose best package to install from decisionQueue
        let mut literals = self.policy.select_preferred_packages(
            &self.pool.borrow(),
            decision_queue,
            rule.borrow().get_required_package(),
        )?;

        let selected_literal = array_shift::<i64>(&mut literals)
            .expect("select_preferred_packages returned an empty literal list");

        // if there are multiple candidates, then branch
        if !literals.is_empty() {
            self.branches.push((literals, level));
        }

        self.set_propagate_learn(level, selected_literal, rule)
    }

    fn analyze(
        &mut self,
        level: i64,
        rule: std::rc::Rc<std::cell::RefCell<Rule>>,
    ) -> anyhow::Result<(i64, i64, GenericRule, i64)> {
        let analyzed_rule = rule.clone();
        let mut rule = rule;
        let mut rule_level = 1_i64;
        let mut num = 0_i64;
        let mut l1num = 0_i64;
        let mut seen: IndexMap<i64, bool> = IndexMap::new();
        let mut learned_literal: Option<i64> = None;
        let mut other_learned_literals: Vec<i64> = Vec::new();

        let mut decision_id = self.decisions.count() as i64;

        self.learned_pool.push(Vec::new());

        'outer: loop {
            let last = self.learned_pool.len() - 1;
            self.learned_pool[last].push(rule.clone());

            for literal in rule.borrow().get_literals() {
                // multiconflictrule is really a bunch of rules in one, so some may not have finished propagating yet
                if rule.borrow().as_multi_conflict().is_some() && !self.decisions.decided(literal) {
                    continue;
                }

                // skip the one true literal
                if self.decisions.satisfy(literal) {
                    continue;
                }

                if seen.contains_key(&literal.abs()) {
                    continue;
                }
                seen.insert(literal.abs(), true);

                let l = self.decisions.decision_level(literal);

                if 1 == l {
                    l1num += 1;
                } else if level == l {
                    num += 1;
                } else {
                    // not level1 or conflict level, add to new rule
                    other_learned_literals.push(literal);

                    if l > rule_level {
                        rule_level = l;
                    }
                }
            }
            // unset($literal); — no-op in Rust

            let mut l1retry = true;
            let mut literal_for_outer: i64 = 0;
            while l1retry {
                l1retry = false;

                if 0 == num && {
                    l1num -= 1;
                    0 == l1num
                } {
                    // all level 1 literals done
                    break 'outer;
                }

                let inner_literal = loop {
                    if decision_id <= 0 {
                        return Err(SolverBugException::new(bformat!("Reached invalid decision id {decision_id} while looking through {} for a literal present in the analyzed rule {}.", rule.borrow().to_php_string(), analyzed_rule.borrow().to_php_string()))
                        .into());
                    }

                    decision_id -= 1;

                    let lit = self.decisions.at_offset(decision_id as usize).0;

                    if seen.contains_key(&lit.abs()) {
                        break lit;
                    }
                };

                seen.shift_remove(&inner_literal.abs());

                if 0 != num && {
                    num -= 1;
                    0 == num
                } {
                    if inner_literal < 0 {
                        self.test_flag_learned_positive_literal = true;
                    }
                    learned_literal = Some(-inner_literal);

                    if 0 == l1num {
                        break 'outer;
                    }

                    for other_literal in &other_learned_literals {
                        seen.shift_remove(&other_literal.abs());
                    }
                    // only level 1 marks left
                    l1num += 1;
                    l1retry = true;
                } else {
                    rule = self.decisions.at_offset(decision_id as usize).1.clone();

                    if rule.borrow().as_multi_conflict().is_some() {
                        // there is only ever exactly one positive decision in a MultiConflictRule
                        for rule_literal in rule.borrow().get_literals() {
                            if !seen.contains_key(&rule_literal.abs())
                                && self.decisions.satisfy(-rule_literal)
                            {
                                let last = self.learned_pool.len() - 1;
                                self.learned_pool[last].push(rule.clone());
                                let l = self.decisions.decision_level(rule_literal);
                                if 1 == l {
                                    l1num += 1;
                                } else if level == l {
                                    num += 1;
                                } else {
                                    // not level1 or conflict level, add to new rule
                                    other_learned_literals.push(rule_literal);

                                    if l > rule_level {
                                        rule_level = l;
                                    }
                                }
                                seen.insert(rule_literal.abs(), true);
                                break;
                            }
                        }

                        l1retry = true;
                    }
                }
                literal_for_outer = inner_literal;
            }
            let _ = literal_for_outer;

            rule = self.decisions.at_offset(decision_id as usize).1.clone();
        }

        let why = (self.learned_pool.len() as i64) - 1;

        let learned_literal = match learned_literal {
            Some(l) => l,
            None => {
                return Err(SolverBugException::new(bformat!(
                    "Did not find a learnable literal in analyzed rule {}.",
                    analyzed_rule.borrow().to_php_string()
                ))
                .into());
            }
        };

        array_unshift::<i64>(&mut other_learned_literals, learned_literal);
        let new_rule = GenericRule::new(
            other_learned_literals,
            rule::RULE_LEARNED,
            rule::ReasonData::Int(why),
        );

        Ok((learned_literal, rule_level, new_rule, why))
    }

    fn analyze_unsolvable_rule(
        &self,
        problem: &mut Problem,
        conflict_rule: std::rc::Rc<std::cell::RefCell<Rule>>,
        rule_seen: &mut IndexMap<i64, bool>,
    ) {
        let why = spl_object_id(conflict_rule.clone());
        rule_seen.insert(why, true);

        if conflict_rule.borrow().get_type() == RuleSet::TYPE_LEARNED {
            let learned_why = self.learned_why[&why];
            let problem_rules = self.learned_pool[learned_why as usize].clone();

            for problem_rule in problem_rules {
                if !rule_seen.contains_key(&spl_object_id(problem_rule.clone())) {
                    self.analyze_unsolvable_rule(problem, problem_rule, rule_seen);
                }
            }

            return;
        }

        if conflict_rule.borrow().get_type() == RuleSet::TYPE_PACKAGE {
            // package rules cannot be part of a problem
            return;
        }

        problem.next_section();
        problem.add_rule(conflict_rule);
    }

    fn analyze_unsolvable(&mut self, conflict_rule: std::rc::Rc<std::cell::RefCell<Rule>>) {
        let mut problem = Problem::new();
        problem.add_rule(conflict_rule.clone());

        let mut rule_seen: IndexMap<i64, bool> = IndexMap::new();

        self.analyze_unsolvable_rule(&mut problem, conflict_rule.clone(), &mut rule_seen);

        let mut seen: IndexMap<i64, bool> = IndexMap::new();
        let literals = conflict_rule.borrow().get_literals();

        for literal in &literals {
            // skip the one true literal
            if self.decisions.satisfy(*literal) {
                continue;
            }
            seen.insert(literal.abs(), true);
        }

        for (decision_literal, why) in self.decisions.iter() {
            // skip literals that are not in this rule
            if !seen.contains_key(&decision_literal.abs()) {
                continue;
            }

            problem.add_rule(why.clone());
            self.analyze_unsolvable_rule(&mut problem, why.clone(), &mut rule_seen);

            let literals = why.borrow().get_literals();
            for literal in &literals {
                // skip the one true literal
                if self.decisions.satisfy(*literal) {
                    continue;
                }
                seen.insert(literal.abs(), true);
            }
        }

        self.problems.push(problem);
    }

    fn run_sat(&mut self) -> anyhow::Result<()> {
        self.propagate_index = 0;

        // here's the main loop:
        // 1) propagate new decisions (only needed once)
        // 2) fulfill root requires/fixed packages
        // 3) fulfill all unresolved rules
        // 4) minimalize solution if we had choices
        // if we encounter a problem, we rewind to a safe level and restart
        // with step 1

        let mut level = 1_i64;
        let mut system_level = level + 1;

        loop {
            if 1 == level {
                let conflict_rule = self.propagate(level);
                if let Some(cr) = conflict_rule {
                    self.analyze_unsolvable(cr);

                    return Ok(());
                }
            }

            // handle root require/fixed package rules
            if level < system_level {
                let mut iterator = self.rules.get_iterator_for(vec![RuleSet::TYPE_REQUEST]);
                let mut backjumped = false;
                while iterator.valid() {
                    let rule = iterator.current();
                    if rule.borrow().is_enabled() {
                        let mut decision_queue: Vec<i64> = Vec::new();
                        let mut none_satisfied = true;

                        for literal in rule.borrow().get_literals() {
                            if self.decisions.satisfy(literal) {
                                none_satisfied = false;
                                break;
                            }
                            if literal > 0 && self.decisions.undecided(literal) {
                                decision_queue.push(literal);
                            }
                        }

                        if none_satisfied && !decision_queue.is_empty() {
                            // if any of the options in the decision queue are fixed, only use those
                            let mut pruned_queue: Vec<i64> = Vec::new();
                            for literal in &decision_queue {
                                if self.fixed_map.contains_key(&literal.abs()) {
                                    pruned_queue.push(*literal);
                                }
                            }
                            if !pruned_queue.is_empty() {
                                decision_queue = pruned_queue;
                            }
                        }

                        if none_satisfied && !decision_queue.is_empty() {
                            let o_level = level;
                            level = self.select_and_install(level, decision_queue, rule)?;

                            if 0 == level {
                                return Ok(());
                            }
                            if level <= o_level {
                                backjumped = true;
                                break;
                            }
                        }
                    }
                    iterator.next();
                }

                system_level = level + 1;

                // the backjump may have undone earlier root decisions, so go over all of them again
                if backjumped {
                    continue;
                }
            }

            if level < system_level {
                system_level = level;
            }

            let mut rules_count = self.rules.count();
            let mut pass = 1_i64;

            self.io
                .write_error_with_verbosity("Looking at all rules.", DEBUG);
            let mut i = 0_i64;
            let mut n = 0_i64;
            while n < rules_count {
                if i == rules_count {
                    if 1 == pass {
                        self.io.write_error_no_newline_with_verbosity(
                            bformat!(
                                "Something's changed, looking at all rules again (pass #{pass})"
                            ),
                            DEBUG,
                        );
                    } else {
                        self.io.overwrite_error_no_newline_with_verbosity(
                            bformat!(
                                "Something's changed, looking at all rules again (pass #{pass})"
                            ),
                            DEBUG,
                        );
                    }

                    i = 0;
                    pass += 1;
                }

                let rule = self.rules.rule_by_id(i);
                if rule.borrow().is_disabled() {
                    i += 1;
                    n += 1;
                    continue;
                }

                let literals = rule.borrow().get_literals();
                let mut decision_queue: Vec<i64> = Vec::new();
                let mut continue_next_rule = false;

                // make sure that
                // * all negative literals are installed
                // * no positive literal is installed
                // i.e. the rule is not fulfilled and we
                // just need to decide on the positive literals
                //
                for literal in &literals {
                    if *literal <= 0 {
                        if !self.decisions.decided_install(*literal) {
                            continue_next_rule = true; // next rule
                            break;
                        }
                    } else {
                        if self.decisions.decided_install(*literal) {
                            continue_next_rule = true; // next rule
                            break;
                        }
                        if self.decisions.undecided(*literal) {
                            decision_queue.push(*literal);
                        }
                    }
                }

                if continue_next_rule {
                    i += 1;
                    n += 1;
                    continue;
                }

                // need to have at least 2 item to pick from
                if decision_queue.len() < 2 {
                    i += 1;
                    n += 1;
                    continue;
                }

                level = self.select_and_install(level, decision_queue, rule)?;

                if 0 == level {
                    return Ok(());
                }

                // backjumped below the root requirements, redo those first
                if level < system_level {
                    break;
                }

                // something changed, so look at all rules again
                rules_count = self.rules.count();
                n = -1;

                i += 1;
                n += 1;
            }

            if level < system_level {
                continue;
            }

            // minimization step
            if !self.branches.is_empty() {
                let mut last_literal: Option<i64> = None;
                let mut last_level: Option<i64> = None;
                let mut last_branch_index = 0_usize;
                let mut last_branch_offset = 0_usize;

                let mut i = (self.branches.len() as i64) - 1;
                while i >= 0 {
                    let (literals, l) = self.branches[i as usize].clone();

                    for (offset, literal) in literals.iter().enumerate() {
                        if *literal > 0 && self.decisions.decision_level(*literal) > l + 1 {
                            last_literal = Some(*literal);
                            last_branch_index = i as usize;
                            last_branch_offset = offset;
                            last_level = Some(l);
                        }
                    }
                    i -= 1;
                }

                if let Some(last_literal_v) = last_literal {
                    let last_level_v = last_level.expect("lastLevel set with lastLiteral");
                    // unset($this->branches[$lastBranchIndex][BRANCH_LITERALS][$lastBranchOffset])
                    self.branches[last_branch_index]
                        .0
                        .remove(last_branch_offset);

                    level = last_level_v;
                    self.revert(level);

                    let why = self.decisions.last_reason();

                    level = self.set_propagate_learn(level, last_literal_v, why)?;

                    if level == 0 {
                        return Ok(());
                    }

                    continue;
                }
            }

            break;
        }
        Ok(())
    }
}
