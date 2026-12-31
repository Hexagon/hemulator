//! Settings of an emulated machine that the user can choose: its model, what is
//! plugged into it and the switches on it.
//!
//! A system lists them in [`System::machine_options`](crate::System::machine_options)
//! and takes them in [`System::set_machine_option`](crate::System::set_machine_option).
//! Frontends show, save and restore whatever is in the list, so a new option
//! needs no code there.

use std::fmt::{self, Debug};

/// Value of an option that the system decides by itself
pub const AUTOMATIC: &str = "Automatic";
pub const ON: &str = "on";
pub const OFF: &str = "off";

/// One setting, with the values that it can have
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineOption {
    /// Unique in the system. It is stored in files, so it must not change.
    pub id: &'static str,
    pub label: &'static str,
    /// Heading for the options next to each other that have the same one, or empty.
    /// It is only shown, and never stored.
    pub group: &'static str,
    /// Empty if it is a text that the user writes
    pub choices: Vec<Choice>,
    /// The value of one of the choices, or the text
    pub value: String,
    /// An example of the text
    pub example: &'static str,
    /// Changing it turns the machine off and on.
    pub restarts: bool,
    /// It depends on the game, so the next game starts without it.
    pub per_game: bool,
    /// It is the model of the machine, which decides what the other options can
    /// be. It is set before them, and a file with a value that is not known is
    /// not opened: the machine would be another one.
    pub defines_machine: bool,
    /// It has no line of its own: its choices after the first are at the end of the list
    /// of another option. It is stored like any other.
    pub joins: Option<Joined>,
    /// What to show in place of the value while the option has no effect, or empty. The
    /// value stays, and is stored.
    pub unused: &'static str,
}

/// The list that shows an option which [`joins`](MachineOption::joins) it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    /// The option with the list
    pub id: &'static str,
    /// The values of that option that it needs, the most suitable last
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Stored in files, so it must not change
    pub value: String,
    pub label: String,
    /// The machines that can have it: values of the option that
    /// [`defines_machine`](MachineOption::defines_machine). All if `None`.
    pub machines: Option<Vec<String>>,
}

impl Choice {
    /// Whether the machine can have it. `None` is a system without models.
    pub fn fits(&self, machine: Option<&str>) -> bool {
        match (&self.machines, machine) {
            (Some(machines), Some(machine)) => machines.iter().any(|m| m == machine),
            _ => true,
        }
    }
}

/// A type whose values are the choices of an option
pub trait OptionValue: Copy + Debug + PartialEq + 'static {
    fn choices() -> Vec<Self>;
    /// Name for the user
    fn label(self) -> String;

    /// Name in files: that of the variant
    fn value(self) -> String {
        format!("{self:?}")
    }

    fn from_value(value: &str) -> Option<Self> {
        let mut choices = Self::choices().into_iter();
        choices.find(|choice| choice.value().eq_ignore_ascii_case(value))
    }
}

/// Without a choice, the system decides.
impl<T: OptionValue> OptionValue for Option<T> {
    fn choices() -> Vec<Self> {
        let choices = T::choices().into_iter().map(Some);
        std::iter::once(None).chain(choices).collect()
    }

    fn label(self) -> String {
        self.map_or_else(|| AUTOMATIC.into(), T::label)
    }

    fn value(self) -> String {
        self.map_or_else(|| AUTOMATIC.into(), T::value)
    }
}

/// A switch
impl OptionValue for bool {
    fn choices() -> Vec<Self> {
        vec![false, true]
    }

    fn label(self) -> String {
        self.value()
    }

    fn value(self) -> String {
        if self { ON } else { OFF }.into()
    }
}

impl MachineOption {
    pub fn new<T: OptionValue>(id: &'static str, label: &'static str, value: T) -> Self {
        let mut choices = T::choices();
        // A value from elsewhere, such as an unusual memory size in a file
        if !choices.contains(&value) {
            choices.push(value);
        }
        let choice = |choice: T| Choice {
            value: choice.value(),
            label: choice.label(),
            machines: None,
        };
        Self {
            id,
            label,
            group: "",
            choices: choices.into_iter().map(choice).collect(),
            value: value.value(),
            example: "",
            restarts: false,
            per_game: false,
            defines_machine: false,
            joins: None,
            unused: "",
        }
    }

    /// A text that the user writes. The system can store it in another form, but
    /// must accept that too.
    pub fn text(id: &'static str, label: &'static str, value: &str, example: &'static str) -> Self {
        Self {
            id,
            label,
            group: "",
            choices: Vec::new(),
            value: value.into(),
            example,
            restarts: false,
            per_game: false,
            defines_machine: false,
            joins: None,
            unused: "",
        }
    }

    pub fn is_text(&self) -> bool {
        self.choices.is_empty()
    }

    /// Show it under a heading, with the options beside it that have the same one.
    pub fn grouped(self, group: &'static str) -> Self {
        Self { group, ..self }
    }

    /// The other options depend on this one.
    pub fn defines_machine(self) -> Self {
        Self {
            defines_machine: true,
            ..self
        }
    }

    /// Show its choices after the first in the list of the option `id`, for the values
    /// that it works with, the most suitable last.
    pub fn joins<T: OptionValue>(self, id: &'static str, fits: impl Fn(T) -> bool) -> Self {
        let values = T::choices().into_iter().filter(|value| fits(*value));
        let values = values.map(T::value).collect();
        Self {
            joins: Some(Joined { id, values }),
            ..self
        }
    }

    /// Whether another choice than the first is made
    pub fn is_changed(&self, value: &str) -> bool {
        self.choices.first().is_some_and(|c| c.value != value)
    }

    /// It has no effect now, for this reason.
    pub fn unused(self, unused: &'static str) -> Self {
        Self { unused, ..self }
    }

    /// Only offer what the machine can have. `M` is the option that
    /// [`defines_machine`](Self::defines_machine), and `T` is this one.
    pub fn limited<M: OptionValue, T: OptionValue>(mut self, fits: impl Fn(M, T) -> bool) -> Self {
        for choice in &mut self.choices {
            let Some(value) = T::from_value(&choice.value) else {
                continue;
            };
            let machines = M::choices().into_iter().filter(|m| fits(*m, value));
            choice.machines = Some(machines.map(M::value).collect());
        }
        self
    }

    /// Offer what the machine has now, also if it is no longer offered for this
    /// `machine`. Call it after [`limited`](Self::limited).
    pub fn keep_current(&mut self, machine: &str) {
        let current = self.choices.iter_mut().find(|c| c.value == self.value);
        if let Some(machines) = current.and_then(|c| c.machines.as_mut()) {
            if !machines.iter().any(|m| m == machine) {
                machines.push(machine.into());
            }
        }
    }

    /// `value` if the machine can have it, or else the nearest one in the list
    pub fn fitting<'a>(&'a self, value: &'a str, machine: Option<&str>) -> &'a str {
        let Some(wanted) = self.choices.iter().position(|c| c.value == value) else {
            return value;
        };
        let choices = self.choices.iter().enumerate();
        let fitting = choices.filter(|(_, choice)| choice.fits(machine));
        let nearest = fitting.min_by_key(|(i, _)| i.abs_diff(wanted));
        nearest.map_or(value, |(_, choice)| &choice.value)
    }

    pub fn restarts(self) -> Self {
        Self {
            restarts: true,
            ..self
        }
    }

    pub fn per_game(self) -> Self {
        Self {
            per_game: true,
            ..self
        }
    }

    /// Tell the user what "Automatic" is at the moment.
    pub fn automatic_is(mut self, current: impl OptionValue) -> Self {
        for choice in &mut self.choices {
            if choice.value == AUTOMATIC {
                choice.label = format!("{AUTOMATIC} ({})", current.label());
            }
        }
        self
    }

    /// Whether it is on or off, for an option that is a switch
    pub fn switch(&self) -> Option<bool> {
        let is_switch = self.choices.iter().map(|c| &c.value).eq([OFF, ON]);
        is_switch.then(|| self.value == ON)
    }

    /// Name of a value for the user
    pub fn label_of<'a>(&'a self, value: &'a str) -> &'a str {
        let choice = self.choices.iter().find(|c| c.value == value);
        choice.map_or(value, |c| &c.label)
    }
}

/// The option that is the model of the machine, if there is one
pub fn machine_model(options: &[MachineOption]) -> Option<&MachineOption> {
    options.iter().find(|option| option.defines_machine)
}

/// [`System::set_machine_option`](crate::System::set_machine_option) did nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionError {
    UnknownOption(String),
    UnknownValue {
        id: String,
        value: String,
    },
    /// The model of the machine cannot have it.
    DoesNotFit {
        id: String,
        value: String,
    },
    /// This computer cannot do it. The text says what the user can do.
    NotHere(String),
    /// It is set, but does nothing on this computer until the user has done what the
    /// text says.
    NotWorking(String),
    /// A part of a text with cheat codes is none.
    NotACode(String),
}

impl fmt::Display for OptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOption(id) => write!(f, "this system has no option {id}"),
            Self::UnknownValue { id, value } => write!(f, "{id} cannot be {value}"),
            Self::DoesNotFit { id, value } => {
                write!(f, "{id} cannot be {value} in this type of machine")
            }
            Self::NotHere(why) | Self::NotWorking(why) => f.write_str(why),
            Self::NotACode(code) => write!(f, "\"{code}\" is not a cheat code for this system"),
        }
    }
}

impl std::error::Error for OptionError {}

impl OptionError {
    pub fn unknown_option(id: &str) -> Self {
        Self::UnknownOption(id.into())
    }
}

/// Read the value of the option `id`.
pub fn parse<T: OptionValue>(id: &str, value: &str) -> Result<T, OptionError> {
    T::from_value(value).ok_or_else(|| OptionError::UnknownValue {
        id: id.into(),
        value: value.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Pad {
        Small,
        Large(u8),
    }

    impl OptionValue for Pad {
        fn choices() -> Vec<Self> {
            vec![Self::Small, Self::Large(6)]
        }

        fn label(self) -> String {
            match self {
                Self::Small => "Small pad".into(),
                Self::Large(n) => format!("Pad with {n} buttons"),
            }
        }
    }

    #[test]
    fn every_choice_is_read_back() {
        let option = MachineOption::new("pad", "Pad", Some(Pad::Large(6))).automatic_is(Pad::Small);
        assert_eq!(option.value, "Large(6)");
        assert_eq!(option.switch(), None);
        let labels: Vec<_> = option.choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Automatic (Small pad)", "Small pad", "Pad with 6 buttons"]
        );
        let values = option.choices.iter().map(|c| parse("pad", &c.value));
        let values: Result<Vec<Option<Pad>>, _> = values.collect();
        assert_eq!(values.unwrap(), Option::<Pad>::choices());
        assert_eq!(option.label_of("Small"), "Small pad");
        assert_eq!(
            parse::<Pad>("pad", "Huge").unwrap_err().to_string(),
            "pad cannot be Huge"
        );
    }

    #[test]
    fn a_value_that_is_not_offered_is_shown() {
        let option = MachineOption::new("pad", "Pad", Pad::Large(9));
        assert_eq!(option.choices.last().unwrap().value, "Large(9)");
    }

    #[test]
    fn a_machine_limits_the_choices() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Model {
            Any,
            Old,
            New,
        }
        impl OptionValue for Model {
            fn choices() -> Vec<Self> {
                vec![Self::Any, Self::Old, Self::New]
            }
            fn label(self) -> String {
                self.value()
            }
        }
        #[derive(Debug, Clone, Copy, PartialEq)]
        struct Memory(u32);
        impl OptionValue for Memory {
            fn choices() -> Vec<Self> {
                [16, 64, 128, 256].map(Self).into()
            }
            fn label(self) -> String {
                self.value()
            }
            fn value(self) -> String {
                self.0.to_string()
            }
            fn from_value(value: &str) -> Option<Self> {
                value.parse().ok().map(Self)
            }
        }
        let fits = |model, Memory(size): Memory| match model {
            Model::Any => true,
            Model::Old => size <= 64,
            Model::New => size >= 128,
        };
        // An unusual size from a file is limited too.
        let option = MachineOption::new("memory", "Memory", Memory(500)).limited(fits);
        let fitting = |value, machine| option.fitting(value, machine);
        assert_eq!(fitting("500", Some("Any")), "500");
        assert_eq!(fitting("500", Some("Old")), "64");
        assert_eq!(fitting("16", Some("Old")), "16");
        assert_eq!(fitting("16", Some("New")), "128");
        assert_eq!(fitting("500", None), "500");
        assert!(!option.choices[0].fits(Some("New")));

        // What a machine has stays, and is offered nowhere else.
        let mut option = MachineOption::new("memory", "Memory", Memory(256)).limited(fits);
        option.keep_current("Old");
        assert_eq!(option.fitting("256", Some("Old")), "256");
        assert_eq!(option.fitting("128", Some("Old")), "64");
        option.value = "16".into();
        option.keep_current("Old");
        assert!(!option.choices[0].fits(Some("New")));
    }

    #[test]
    fn switches_are_on_or_off() {
        let option = MachineOption::new("tv", "TV", true);
        assert_eq!(option.switch(), Some(true));
        assert_eq!(parse("tv", "off"), Ok(false));
        assert!(parse::<bool>("tv", "maybe").is_err());
    }
}
