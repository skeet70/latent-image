use core::mem::MaybeUninit;
use xm1_saclac_calc::{exposure::{context::ExposureContext, ports::{InPlace, Placement}}, selection::ROWS};
use xm1_saclac_interface::calc::SharedAddress;
use xm1_saclac_shared::{in_place::{elements, InPlaceCell}, place_field};

/// Addresses into the canonical context, whose borrowed container cannot move while this lives.
/// Only C-layout measurements, subject lists and plain arrays cross the native boundary.
pub struct ExposurePlacement<'a> {
    context: &'a InPlaceCell<ExposureContext>,
    columns: [SharedAddress; ROWS],
    measurements: [SharedAddress; ROWS],
    subjects: [SharedAddress; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AddressWidth;

fn address<T>(value: &T) -> Result<SharedAddress, AddressWidth> {
    u32::try_from(core::ptr::from_ref(value) as usize).map(SharedAddress).map_err(|_| AddressWidth)
}

impl<'a> ExposurePlacement<'a> {
    /// Construct after placing the context in its persistent guest storage.
    /// A host pointer outside the guest's 32-bit address space is refused, never truncated.
    #[allow(unsafe_code)]
    pub(crate) fn initialize(slot: &mut MaybeUninit<Self>, context: &'a InPlaceCell<ExposureContext>) -> Result<(), AddressWidth> {
        let _ = |value: &Self| { let Self { context: _, columns: _, measurements: _, subjects: _ } = value; };
        let exposure = context.borrow();
        unsafe {
            place_field!(slot, context).write(context);
            for (out, entry) in elements(place_field!(slot, columns)).iter_mut().zip(&exposure.selection.columns) {
                out.write(address(&entry.regions)?);
            }
            for (out, entry) in elements(place_field!(slot, measurements)).iter_mut().zip(&exposure.selection.rows) {
                out.write(address(&entry.measurement)?);
            }
            let subjects = elements(place_field!(slot, subjects));
            subjects[0].write(address(&exposure.binding.subjects)?);
            subjects[1].write(address(&exposure.binding.summary)?);
            subjects[2].write(address(&exposure.snapshot.subjects)?);
            subjects[3].write(address(&exposure.snapshot.table_words)?);
        }
        Ok(())
    }

    pub fn context(&self) -> &'a InPlaceCell<ExposureContext> { self.context }
}

impl Placement for ExposurePlacement<'_> {
    fn address(&mut self, block: InPlace) -> SharedAddress {
        match block {
            InPlace::ColumnRegions(row) => self.columns[row.get()],
            InPlace::RowMeasurement(row) => self.measurements[row.get()],
            InPlace::BoundSubjects => self.subjects[0],
            InPlace::BoundSummary => self.subjects[1],
            InPlace::SnapshotSubjects => self.subjects[2],
            InPlace::SnapshotTables => self.subjects[3],
        }
    }
}
