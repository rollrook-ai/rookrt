use runa_bin::{Constant, TypeSpec};
use runa_eval::{Budget, ConstantHost, Evaluator, Frame as Memory, Value};

/// Typed values as the run keeps them outside a frame, as constants: copied into and out of a
/// frame's heap, shown as Python shows them, and the annotations they are checked against named.
pub struct Typed;

impl Typed {
    /// A constant as a value of a frame, its lists and dicts copied into the frame's heap.
    pub fn into_frame(memory: &mut Memory, constant: &Constant) -> Value {
        let mut host = ConstantHost::new(&[]);
        let mut budget = Budget::new();
        Evaluator::new(memory, &mut host, &mut budget).from_constant(constant)
    }

    /// A value of a frame as a constant: a deep copy out of its heap.
    pub fn constant_of(memory: &mut Memory, value: &Value) -> Constant {
        let mut host = ConstantHost::new(&[]);
        let mut budget = Budget::new();
        Evaluator::new(memory, &mut host, &mut budget).to_constant(value)
    }

    /// A constant as Python's `repr()` writes it.
    pub fn repr(constant: &Constant) -> String {
        let mut memory = Memory::new(0);
        let value = Typed::into_frame(&mut memory, constant);
        let mut host = ConstantHost::new(&[]);
        let mut budget = Budget::new();
        Evaluator::new(&mut memory, &mut host, &mut budget).repr_of(&value)
    }

    /// A constant as Python's `str()` shows it: text as it is, everything else as its `repr()`.
    pub fn str_of(constant: &Constant) -> String {
        match constant {
            Constant::Str { value } => value.clone(),
            Constant::Failure { message, .. } => message.clone(),
            other => Typed::repr(other),
        }
    }

    /// The Python type name of a constant, as the debugger shows it beside the value.
    pub fn type_name(constant: &Constant) -> &'static str {
        match constant {
            Constant::None => "None",
            Constant::Bool { .. } => "bool",
            Constant::Int { .. } => "int",
            Constant::Float { .. } => "float",
            Constant::Str { .. } => "str",
            Constant::List { .. } => "list",
            Constant::Tuple { .. } => "tuple",
            Constant::Dict { .. } => "dict",
            Constant::Range { .. } => "range",
            Constant::Skill { .. } => "Skill",
            Constant::ShResult { .. } => "ShResult",
            Constant::Job { .. } => "Job",
            Constant::Timer { .. } => "Timer",
            Constant::Window { .. } => "Window",
            Constant::Failure { failure, .. } => failure.as_str(),
        }
    }

    /// An annotation as it is written in Python, as a type check's failure names it.
    pub fn spec_text(spec: &TypeSpec) -> String {
        let join = |list_specs: &[TypeSpec]| {
            list_specs
                .iter()
                .map(Typed::spec_text)
                .collect::<Vec<String>>()
                .join(", ")
        };
        match spec {
            TypeSpec::Any => "Any".to_string(),
            TypeSpec::None => "None".to_string(),
            TypeSpec::Bool => "bool".to_string(),
            TypeSpec::Int => "int".to_string(),
            TypeSpec::Float => "float".to_string(),
            TypeSpec::Str => "str".to_string(),
            TypeSpec::List { item } => format!("list[{}]", Typed::spec_text(item)),
            TypeSpec::Dict { key, value } => {
                format!(
                    "dict[{}, {}]",
                    Typed::spec_text(key),
                    Typed::spec_text(value)
                )
            }
            TypeSpec::Tuple { list_items } => format!("tuple[{}]", join(list_items)),
            TypeSpec::TupleOf { item } => format!("tuple[{}, ...]", Typed::spec_text(item)),
            TypeSpec::Union { list_options } => list_options
                .iter()
                .map(Typed::spec_text)
                .collect::<Vec<String>>()
                .join(" | "),
            TypeSpec::Literal { list_values } => format!(
                "Literal[{}]",
                list_values
                    .iter()
                    .map(Typed::repr)
                    .collect::<Vec<String>>()
                    .join(", ")
            ),
            TypeSpec::Range => "range".to_string(),
            TypeSpec::ShResult => "ShResult".to_string(),
            TypeSpec::Job { result } => format!("Job[{}]", Typed::spec_text(result)),
            TypeSpec::Timer => "Timer".to_string(),
            TypeSpec::Window => "Window".to_string(),
            TypeSpec::Skill => "Skill".to_string(),
            TypeSpec::Failure { failure } => failure.as_str().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_show_as_python_shows_them() {
        let list = Constant::List {
            list_items: vec![Constant::str("a"), Constant::Int { value: 2 }],
        };
        assert_eq!(Typed::repr(&list), "['a', 2]");
        assert_eq!(Typed::str_of(&Constant::str("a")), "a");
        assert_eq!(Typed::str_of(&Constant::None), "None");
        assert_eq!(Typed::type_name(&list), "list");
        let spec = TypeSpec::Union {
            list_options: vec![
                TypeSpec::List {
                    item: Box::new(TypeSpec::Str),
                },
                TypeSpec::None,
            ],
        };
        assert_eq!(Typed::spec_text(&spec), "list[str] | None");
    }

    #[test]
    fn a_constant_crosses_into_a_frame_and_back_as_a_copy() {
        let mut memory = Memory::new(1);
        let dict = Constant::Dict {
            list_entries: vec![(Constant::str("k"), Constant::Float { value: 0.5 })],
        };
        let value = Typed::into_frame(&mut memory, &dict);
        assert!(matches!(value, Value::Dict { .. }));
        assert_eq!(Typed::constant_of(&mut memory, &value), dict);
    }
}
