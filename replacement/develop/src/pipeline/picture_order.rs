//! Which operations of a picture start next, by rules read from a table source.
//!
//! An operation has an event for its start and one for its end. A rule names an event, the conditions it applies under and
//! the events that come before it.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct Event(pub(crate) u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Condition(pub(crate) u32);

/// A place in the table source.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Place(pub(crate) u32);

/// Never reached. An event that needs it does not belong to the picture.
const NEVER: Event = Event(215);
/// The one event that is still decided by its rules while a picture is being dropped.
const DROPPED: Event = Event(210);
const END: u32 = u32::MAX;
/// The class of an operation's start and end.
const OPERATION: u32 = 0xf000_0000;
const WORD: u32 = 4;
const LIST_BYTES: u32 = 8;
const RULE_BYTES: u32 = 12;

pub(crate) trait Source {
    fn word(&self, at: Place) -> u32;
}

/// The rules by the kind of picture, of which the first list that applies counts, the rules by feature, of which all count, and the
/// class of each event.
#[derive(Clone, Copy)]
pub(crate) struct Tables {
    pub(crate) kinds: Place,
    pub(crate) features: Place,
    pub(crate) classes: Place,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mark {
    /// Belongs to the picture.
    Expected,
    /// Waits for an earlier event.
    Waiting,
}

pub(crate) trait Picture {
    fn holds(&self, condition: Condition) -> bool;
    fn reached(&self, event: Event) -> bool;
    /// Whether an operation of the picture has failed.
    fn failed(&self) -> bool;
    /// Whether `event` came from a failed operation or waited for one.
    fn lost(&self, event: Event) -> bool;
    /// Whether the picture is dropped: what has not started counts as reached.
    fn dropped(&self) -> bool;
    fn mark(&mut self, mark: Mark, event: Event);
    fn unmark(&mut self, mark: Mark, event: Event);
    /// Counts `event` as reached although its operation never ran.
    fn pass_over(&mut self, event: Event);
    fn lose(&mut self, event: Event);
    /// Loses the end of the operation that `start` would start, and what it reports on its way.
    fn lose_operation(&mut self, start: Event);
    /// Counts the operation that `start` would start as failed, its events as reached, and the file it would save as done.
    fn give_up(&mut self, start: Event);
    fn start(&mut self, event: Event);
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Verdict {
    Ready,
    Wait,
    Lost,
    Foreign,
}

struct Order<'a, S, P> {
    source: &'a S,
    tables: Tables,
    picture: &'a mut P,
}

/// Decides every event of the picture once and starts those whose earlier events are reached. After a failure, an operation that
/// needs what failed never starts, also when a mark stands between them. The marks themselves go on: they free buffers and send
/// reports.
pub(crate) fn advance<S: Source, P: Picture>(source: &S, tables: Tables, picture: &mut P) {
    let mut order = Order { source, tables, picture };
    if order.picture.failed() {
        while order.pass(Pass::SpreadLosses) {}
    }
    order.pass(Pass::Decide);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// Loses every event that needs a lost one. True when that lost another.
    SpreadLosses,
    Decide,
}

fn after(place: Place, bytes: u32) -> Place {
    Place(place.0.wrapping_add(bytes))
}

impl<S: Source, P: Picture> Order<'_, S, P> {
    /// The rules of a list, if its condition holds. `None` past the last list.
    #[inline(never)]
    fn list(&self, list: Place) -> Option<Option<Place>> {
        let condition = self.source.word(list);
        (condition != END).then(|| self.picture.holds(Condition(condition)).then(|| Place(self.source.word(after(list, WORD)))))
    }

    fn event(&self, rule: Place) -> Option<Event> {
        let event = self.source.word(rule);
        (event != END).then_some(Event(event))
    }

    fn is_operation(&self, event: Event) -> bool {
        let mut class = self.tables.classes;
        while let Some(current) = self.event(class) {
            let value = self.source.word(after(class, WORD));
            if current == event && value != END {
                return value == OPERATION;
            }
            class = after(class, LIST_BYTES);
        }
        false
    }

    fn kind(&self) -> Option<Place> {
        let mut list = self.tables.kinds;
        while let Some(rules) = self.list(list) {
            if rules.is_some() {
                return rules;
            }
            list = after(list, LIST_BYTES);
        }
        None
    }

    /// The next rule for `event` from `rule` on in its list.
    #[inline(never)]
    fn rule_for(&self, event: Event, mut rule: Place) -> Option<Place> {
        while let Some(current) = self.event(rule) {
            if current == event {
                return Some(rule);
            }
            rule = after(rule, RULE_BYTES);
        }
        None
    }

    /// Whether a rule of the picture's kind decides `event`.
    fn kind_decides(&self, event: Event) -> bool {
        let mut list = self.tables.kinds;
        while let Some(rules) = self.list(list) {
            if rules.is_some_and(|rules| self.rule_for(event, rules).is_some()) {
                return true;
            }
            list = after(list, LIST_BYTES);
        }
        false
    }

    fn applies(&self, rule: Place) -> bool {
        let mut guard = Place(self.source.word(after(rule, WORD)));
        if guard.0 == 0 {
            return true;
        }
        let mut any = false;
        loop {
            let condition = self.source.word(guard);
            if condition == END {
                return any;
            }
            if !self.picture.holds(Condition(condition)) {
                return false;
            }
            any = true;
            guard = after(guard, WORD);
        }
    }

    #[inline(never)]
    fn needs(&self, rule: Place, lost: Verdict) -> Verdict {
        if !self.applies(rule) {
            return Verdict::Ready;
        }
        let mut need = Place(self.source.word(after(rule, 2 * WORD)));
        let mut verdict = Verdict::Ready;
        while let Some(event) = self.event(need) {
            verdict = verdict.max(match event {
                NEVER => Verdict::Foreign,
                event if self.picture.lost(event) => lost,
                event if self.picture.reached(event) => Verdict::Ready,
                _ => Verdict::Wait,
            });
            need = after(need, WORD);
        }
        verdict
    }

    /// The verdict of the rules for `event` that stand together from `rule` on, and of those in every other list by feature. A lost
    /// need counts as `lost`.
    #[inline(never)]
    fn verdict(&self, event: Event, rule: Place, own: Option<Place>, lost: Verdict) -> Verdict {
        let mut verdict = Verdict::Ready;
        let mut current = rule;
        while self.event(current) == Some(event) {
            verdict = verdict.max(self.needs(current, lost));
            current = after(current, RULE_BYTES);
        }
        let mut list = self.tables.features;
        while let Some(rules) = self.list(list) {
            let mut other = rules.filter(|_| own != Some(list));
            while let Some(place) = other.and_then(|rules| self.rule_for(event, rules)) {
                verdict = verdict.max(self.needs(place, lost));
                other = Some(after(place, RULE_BYTES));
            }
            list = after(list, LIST_BYTES);
        }
        verdict
    }

    fn decide(&mut self, rules: Place, own: Option<Place>) {
        let mut rule = rules;
        let mut previous = None;
        while let Some(event) = self.event(rule) {
            if previous != Some(event) {
                self.decide_event(event, rule, own);
            }
            previous = Some(event);
            rule = after(rule, RULE_BYTES);
        }
    }

    fn decide_event(&mut self, event: Event, rule: Place, own: Option<Place>) {
        self.picture.mark(Mark::Expected, event);
        if self.picture.reached(event) {
            return;
        }
        if self.picture.dropped() && event != DROPPED {
            self.picture.pass_over(event);
            if self.is_operation(event) {
                self.picture.pass_over(Event(event.0 + 1));
            }
            return;
        }
        if own.is_some() && !cfg!(order_control_kind_ignored) && self.kind_decides(event) {
            return;
        }
        let mut verdict = self.verdict(event, rule, own, Verdict::Lost);
        if verdict == Verdict::Lost && !self.is_operation(event) {
            verdict = self.verdict(event, rule, own, Verdict::Ready);
        }
        match verdict {
            Verdict::Ready => self.picture.start(event),
            Verdict::Wait => self.picture.mark(Mark::Waiting, event),
            Verdict::Lost => self.picture.give_up(event),
            Verdict::Foreign => self.picture.unmark(Mark::Expected, event),
        }
    }

    fn pass(&mut self, pass: Pass) -> bool {
        let mut lost = false;
        let mut list = self.tables.features;
        while let Some(rules) = self.list(list) {
            if let Some(rules) = rules {
                lost |= self.run(pass, rules, Some(list));
            }
            list = after(list, LIST_BYTES);
        }
        if let Some(rules) = self.kind() {
            lost |= self.run(pass, rules, None);
        }
        lost
    }

    #[inline(never)]
    fn run(&mut self, pass: Pass, rules: Place, own: Option<Place>) -> bool {
        match pass {
            Pass::SpreadLosses => self.spread_in(rules, own),
            Pass::Decide => {
                self.decide(rules, own);
                false
            }
        }
    }

    fn spread_in(&mut self, rules: Place, own: Option<Place>) -> bool {
        let mut spread = false;
        let mut rule = rules;
        while let Some(event) = self.event(rule) {
            if !self.picture.lost(event) && self.verdict(event, rule, own, Verdict::Lost) == Verdict::Lost {
                let operation = self.is_operation(event);
                if !operation || !self.picture.reached(event) {
                    self.picture.lose(event);
                    if operation {
                        self.picture.lose_operation(event);
                    }
                    spread = true;
                }
            }
            rule = after(rule, RULE_BYTES);
        }
        spread
    }
}
