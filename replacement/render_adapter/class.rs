//! The callers each drawer entry can receive: every `bl` to it in the seven stock images, plus the bank's own
//! calls through the published entry word. An entry with any other return address halts.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReturnAddress(pub u32);

/// `[__rb_image_start, __rb_image_end)`, the bank code that calls an entry by its stock address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BankText { pub start: u32, pub end: u32 }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeCaller {
    /// `0x0116768c`, the menu list.
    MenuList,
    /// `0x0116bff4`.
    SecondaryTree,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickerCaller {
    /// `0x01168bb8`.
    ValuePicker,
    /// `0x01169160`.
    Picker9304,
    /// `0x01169914`.
    Picker9a14,
    /// `0x01169e2c`.
    ButtonAssignment,
    /// `0x0116a710`.
    Pickera8b0,
    /// `0x0116b434`, first call.
    Pickerb52c,
    /// `0x0116b434`, second call.
    Pickerb568,
    /// `0x0116c4f0`.
    FnPicker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneCaller {
    /// `0x0115815c`, the stock draw root.
    DrawRoot,
    /// `0x011586cc`.
    Pane86e4,
    /// `0x011587f4`.
    Pane8808,
    /// `0x0116768c`, the menu list.
    MenuList,
    /// `0x01168bb8`, the value picker.
    ValuePicker,
    /// `0x0116a710`.
    Panea784,
    /// The bank's verb-page draw.
    Bank,
}

impl ReturnAddress {
    pub fn tree(self) -> Option<TreeCaller> {
        match self.0 {
            0x01167a60 => Some(TreeCaller::MenuList),
            0x0116c058 => Some(TreeCaller::SecondaryTree),
            _ => None,
        }
    }

    pub fn picker(self) -> Option<PickerCaller> {
        match self.0 {
            0x01168ce4 => Some(PickerCaller::ValuePicker),
            0x01169308 => Some(PickerCaller::Picker9304),
            0x01169a18 => Some(PickerCaller::Picker9a14),
            0x0116a1bc => Some(PickerCaller::ButtonAssignment),
            0x0116a8b4 => Some(PickerCaller::Pickera8b0),
            0x0116b530 => Some(PickerCaller::Pickerb52c),
            0x0116b56c => Some(PickerCaller::Pickerb568),
            0x0116c588 => Some(PickerCaller::FnPicker),
            _ => None,
        }
    }

    pub fn pane(self, bank: BankText) -> Option<PaneCaller> {
        match self.0 {
            0x01158184 => Some(PaneCaller::DrawRoot),
            0x011586e8 => Some(PaneCaller::Pane86e4),
            0x0115880c => Some(PaneCaller::Pane8808),
            0x01167a14 => Some(PaneCaller::MenuList),
            0x01168c6c => Some(PaneCaller::ValuePicker),
            0x0116a788 => Some(PaneCaller::Panea784),
            address if bank.start <= address && address < bank.end => Some(PaneCaller::Bank),
            _ => None,
        }
    }
}
