//! Course variables: typed storage, comparisons and trigger set operations.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use scormcraft_core::schema::{ComparisonOperator, Condition, LogicOperator, ScalarValue, SetOperator, Variable, VariableType};
use scormcraft_core::Id;
use serde::{Deserialize, Serialize};

/// Numbers are clamped so repeated multiplication can't reach infinity and
/// break every later comparison.
pub const NUMBER_LIMIT: f64 = 1e15;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Variables {
    values: BTreeMap<Id, ScalarValue>,
    #[serde(skip)]
    types: BTreeMap<Id, VariableType>,
}

fn clamp(n: f64) -> f64 {
    if n.is_nan() { 0.0 } else { n.clamp(-NUMBER_LIMIT, NUMBER_LIMIT) }
}

fn type_of(v: &ScalarValue) -> VariableType {
    match v {
        ScalarValue::Bool(_) => VariableType::Boolean,
        ScalarValue::Number(_) => VariableType::Number,
        ScalarValue::String(_) => VariableType::String,
    }
}

impl Variables {
    pub fn new(defs: &[Variable]) -> Self {
        let mut v = Self::default();
        for d in defs {
            v.types.insert(d.id.clone(), d.kind);
            v.values.insert(d.id.clone(), d.default_value.clone());
        }
        v
    }

    /// Restore saved values, keeping only ones that still match a defined
    /// variable and its type.
    pub fn restore(&mut self, saved: Variables) {
        for (id, value) in saved.values {
            if self.types.get(&id) == Some(&type_of(&value)) {
                self.values.insert(id, value);
            }
        }
    }

    pub fn get(&self, id: &Id) -> Option<&ScalarValue> {
        self.values.get(id)
    }

    /// Apply a trigger's set operation. Returns whether the value changed.
    /// Operations that don't fit the variable's type are ignored.
    pub fn apply(&mut self, id: &Id, op: SetOperator, operand: &ScalarValue) -> bool {
        let (Some(kind), Some(current)) = (self.types.get(id), self.values.get(id)) else { return false };
        let next = match (op, current, operand) {
            (SetOperator::Set, _, v) if type_of(v) == *kind => match v {
                ScalarValue::Number(n) => ScalarValue::Number(clamp(*n)),
                other => other.clone(),
            },
            (SetOperator::Add, ScalarValue::Number(a), ScalarValue::Number(b)) => ScalarValue::Number(clamp(a + b)),
            (SetOperator::Subtract, ScalarValue::Number(a), ScalarValue::Number(b)) => ScalarValue::Number(clamp(a - b)),
            (SetOperator::Multiply, ScalarValue::Number(a), ScalarValue::Number(b)) => ScalarValue::Number(clamp(a * b)),
            (SetOperator::Divide, ScalarValue::Number(a), ScalarValue::Number(b)) if *b != 0.0 => ScalarValue::Number(clamp(a / b)),
            (SetOperator::Add, ScalarValue::String(a), ScalarValue::String(b)) => {
                ScalarValue::String(format!("{a}{b}").chars().take(scormcraft_core::limits::MAX_TEXT).collect())
            }
            (SetOperator::Toggle, ScalarValue::Bool(b), _) => ScalarValue::Bool(!b),
            _ => return false,
        };
        if &next == current {
            return false;
        }
        self.values.insert(id.clone(), next);
        true
    }

    /// Set from a control such as a slider. Same type rules as `Set`.
    pub fn set(&mut self, id: &Id, value: ScalarValue) -> bool {
        self.apply(id, SetOperator::Set, &value)
    }

    pub fn holds(&self, c: &Condition) -> bool {
        let right = match &c.compare_variable_id {
            Some(other) => self.get(other),
            None => Some(&c.value),
        };
        self.get(&c.variable_id).zip(right).is_some_and(|(left, right)| compare(left, c.operator, right))
    }

    /// Conditions fold left to right; each one's operator joins it to the
    /// result so far. No conditions means true.
    pub fn all_hold(&self, conditions: &[Condition]) -> bool {
        let mut iter = conditions.iter();
        let Some(first) = iter.next() else { return true };
        iter.fold(self.holds(first), |acc, c| match c.logic_operator.unwrap_or(LogicOperator::And) {
            LogicOperator::And => acc && self.holds(c),
            LogicOperator::Or => acc || self.holds(c),
        })
    }
}

/// Compare two scalars. Values of different types are only ever unequal.
pub fn compare(left: &ScalarValue, op: ComparisonOperator, right: &ScalarValue) -> bool {
    let ord = match (left, right) {
        (ScalarValue::Number(a), ScalarValue::Number(b)) => a.partial_cmp(b),
        (ScalarValue::String(a), ScalarValue::String(b)) => Some(a.cmp(b)),
        (ScalarValue::Bool(a), ScalarValue::Bool(b)) => Some(a.cmp(b)),
        _ => None,
    };
    use ComparisonOperator::*;
    match (op, ord) {
        (Eq, Some(o)) => o == Ordering::Equal,
        (Ne, Some(o)) => o != Ordering::Equal,
        (Ne, None) => true,
        (Gt, Some(o)) => o == Ordering::Greater,
        (Lt, Some(o)) => o == Ordering::Less,
        (Ge, Some(o)) => o != Ordering::Less,
        (Le, Some(o)) => o != Ordering::Greater,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(n: u32) -> Id {
        Id::try_from(format!("{n:08x}-0000-4000-8000-000000000000")).unwrap()
    }

    fn vars() -> Variables {
        let defs: Vec<Variable> = serde_json::from_value(json!([
            { "id": id(1).to_string(), "name": "score", "type": "number", "defaultValue": 0 },
            { "id": id(2).to_string(), "name": "done", "type": "boolean", "defaultValue": false },
            { "id": id(3).to_string(), "name": "name", "type": "string", "defaultValue": "" }
        ]))
        .unwrap();
        Variables::new(&defs)
    }

    #[test]
    fn set_operations_respect_types_and_limits() {
        let mut v = vars();
        assert!(v.apply(&id(1), SetOperator::Add, &ScalarValue::Number(5.0)));
        assert!(v.apply(&id(1), SetOperator::Multiply, &ScalarValue::Number(3.0)));
        assert_eq!(v.get(&id(1)), Some(&ScalarValue::Number(15.0)));
        for _ in 0..40 {
            v.apply(&id(1), SetOperator::Multiply, &ScalarValue::Number(1e6));
        }
        assert_eq!(v.get(&id(1)), Some(&ScalarValue::Number(NUMBER_LIMIT)));

        assert!(v.apply(&id(2), SetOperator::Toggle, &ScalarValue::Bool(true)));
        assert_eq!(v.get(&id(2)), Some(&ScalarValue::Bool(true)));
        // Wrong type for the variable: ignored.
        assert!(!v.apply(&id(2), SetOperator::Set, &ScalarValue::Number(1.0)));
        assert!(!v.apply(&id(9), SetOperator::Set, &ScalarValue::Number(1.0)));
        // No change reports false so variableChange triggers don't fire.
        assert!(!v.apply(&id(2), SetOperator::Set, &ScalarValue::Bool(true)));
    }

    #[test]
    fn conditions_fold_left_to_right() {
        let mut v = vars();
        v.set(&id(1), ScalarValue::Number(7.0));
        let cond = |n: f64, op: &str, logic: Option<&str>| -> Condition {
            serde_json::from_value(json!({ "variableId": id(1).to_string(), "operator": op, "value": n, "logicOperator": logic })).unwrap()
        };
        assert!(v.all_hold(&[]));
        assert!(v.all_hold(&[cond(5.0, ">", None), cond(10.0, "<", Some("and"))]));
        assert!(!v.all_hold(&[cond(5.0, "<", None), cond(10.0, "<", Some("and"))]));
        assert!(v.all_hold(&[cond(5.0, "<", None), cond(7.0, "==", Some("or"))]));
        // ((false or true) and false) = false: left fold, not precedence.
        assert!(!v.all_hold(&[cond(5.0, "<", None), cond(7.0, "==", Some("or")), cond(1.0, "<", Some("and"))]));
    }

    #[test]
    fn a_condition_can_compare_two_variables() {
        let mut v = vars();
        v.set(&id(1), ScalarValue::Number(7.0));
        let cond = |other: u32, op: &str| -> Condition {
            serde_json::from_value(json!({ "variableId": id(1).to_string(), "operator": op, "value": 0, "compareVariableId": id(other).to_string() })).unwrap()
        };
        assert!(v.all_hold(&[cond(1, "==")]));
        assert!(!v.all_hold(&[cond(1, "<")]));
        // Another type is never equal; an unknown variable never holds.
        assert!(!v.all_hold(&[cond(2, "==")]));
        assert!(!v.all_hold(&[cond(9, "==")]));
    }

    #[test]
    fn mixed_types_are_unequal() {
        let s = ScalarValue::String("5".into());
        let n = ScalarValue::Number(5.0);
        assert!(!compare(&s, ComparisonOperator::Eq, &n));
        assert!(compare(&s, ComparisonOperator::Ne, &n));
        assert!(!compare(&s, ComparisonOperator::Gt, &n));
    }
}
