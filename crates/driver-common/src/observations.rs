//! Conteggi delle classi native; la tabella delle perdite resta l'autorita'.
use crate::{ColType, ObservedValueClass};
use plenora_io_core::{
    loss_table::{self, NativeDriver, NativeElement, TransportDirection},
    LossReport,
};

#[derive(Clone, Copy, Default)]
pub struct AttributeObservations {
    classes: [u64; 6],
    pub structured: u64,
    pub wide_text: u64,
    pub precision: u64,
}
impl AttributeObservations {
    pub fn observe(
        &mut self,
        class: ObservedValueClass,
        structured: bool,
        wide_text: bool,
        precision: bool,
    ) {
        let index = match class {
            ObservedValueClass::Null => 0,
            ObservedValueClass::Integer => 1,
            ObservedValueClass::WideInteger => 2,
            ObservedValueClass::Number => 3,
            ObservedValueClass::Boolean => 4,
            ObservedValueClass::Text => 5,
        };
        self.classes[index] += 1;
        self.structured += u64::from(structured);
        self.wide_text += u64::from(wide_text);
        self.precision += u64::from(precision);
    }
    #[must_use]
    pub fn total(&self) -> u64 {
        self.classes.iter().sum()
    }
    #[must_use]
    pub const fn converted(&self, target: ColType) -> u64 {
        match target {
            ColType::Text => {
                self.classes[1]
                    + self.classes[2]
                    + self.classes[3]
                    + self.classes[4]
                    + self.wide_text
            }
            ColType::Number => self.classes[1] + self.classes[2],
            ColType::Integer | ColType::Boolean => 0,
        }
    }
}

pub fn coordinate_precision(
    loss: &mut LossReport,
    driver: NativeDriver,
    text: &str,
    layer: u64,
    column: u64,
) {
    loss_table::observe_native(
        loss,
        (driver, TransportDirection::Read),
        NativeElement::CoordinatePrecision,
        u64::from(crate::decimal_value_changes(text)),
        layer,
        Some(column),
    );
}
