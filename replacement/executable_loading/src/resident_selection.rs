use core::mem::offset_of;
use crate::nand::BLOCK_BYTES;
use crate::resident_transactions::{Boundary, Transaction};
use crate::nand::dma_native::ClockBinding;
use crate::protocol::Request;
use crate::ProducerCompletion;
#[cfg(loading_resident_indexed)]
use crate::{
    native::NativeDestination,
    nand::{
        dma_native::{DrainContract, KernelLeafContract, NandReadPorts},
        dma_read::{AdmissionError, BlockClassifier, DmaReadOwner, IndexedBlock, ReadOutcome, ReadPlan},
    },
};
#[cfg(any(loading_resident_indexed, loading_resident_calibration))]
use crate::{nand::dma_read::{BlockCount, ByteCount, Deadline, Failure, PrimaryError, ReadReport}, Retention};
#[cfg(loading_resident_calibration)]
use crate::{nand::dma_read::{CleanupError, Instant, LowerStatus}, resident_calibration::Target};
#[cfg(all(loading_resident_indexed, loading_resident_calibration))]
use crate::resident_calibration::{CACHE_BASE, TEMPLATE_BYTES, TEMPLATE_START};

const INVALID_SELECTION: i32 = -30;
const BLOCK_SHIFT: u32 = BLOCK_BYTES.trailing_zeros();
const AUXILIARY_ROWS: *const IndexedRead = 0x007c_8db0 as *const IndexedRead;
const REGION_ROWS: *const IndexedRead = 0x007c_8dd4 as *const IndexedRead;
const OVERLAY_ROWS: *const IndexedRead = 0x007c_8f9c as *const IndexedRead;
const REGION_FONTS: *const u32 = 0x007c_8ff0 as *const u32;
const FONT_ROWS: *const FontRead = 0x007c_907c as *const FontRead;
const ACTIVE_FONT: *mut u32 = 0x0082_857c as *mut u32;
const ACTIVE_AUXILIARY: *mut u32 = 0x0082_87f4 as *mut u32;

#[repr(transparent)]
#[derive(Clone, Copy)]
struct FlashOffset(u32);

#[repr(transparent)]
#[derive(Clone, Copy)]
struct TransferBlocks(u32);

#[repr(transparent)]
#[derive(Clone, Copy)]
struct Destination(u32);

#[repr(C)]
#[derive(Clone, Copy)]
struct IndexedRead {
    offset: FlashOffset,
    count: TransferBlocks,
    destination: Destination,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FontRead {
    read: IndexedRead,
    enabled: u32,
}

struct Selection<const N: usize>(usize);

impl<const N: usize> Selection<N> {
    fn new(raw: u32) -> Option<Self> {
        let index = raw as usize;
        (index < N).then_some(Self(index))
    }
}

#[repr(C)]
struct SectionDescriptor {
    _kind: u32,
    destination: Destination,
    _resident: [u32; 3],
    offset: FlashOffset,
    flash_bytes: u32,
}

#[repr(u32)]
#[derive(Clone, Copy)]
pub(super) enum ResourceSection { Two = 2, Three = 3 }

#[repr(u32)]
#[derive(Clone, Copy)]
enum ReadSet { PageZeroSpare = 0, PublishedTable = 1 }

#[derive(Clone, Copy)]
enum IndexedOperation {
    FixedBlock,
    Auxiliary,
    Region,
    Font,
    Overlay,
    SectionTwo,
    SectionThree,
    #[cfg(loading_resident_calibration)]
    Template(Target),
}

#[cfg(loading_resident_indexed)]
impl IndexedOperation {
    fn admits(self, destination: Destination, bytes: usize) -> bool {
        let (base, max_blocks) = match self {
            Self::FixedBlock => return bytes == 0,
            Self::Auxiliary => (0x005b_c000, 3),
            Self::Region => (0x0039_c000, 1),
            Self::Font => (0x003b_c000, 11),
            Self::Overlay => (0x0045_c000, 11),
            Self::SectionTwo => (0x0013_0000, 19),
            Self::SectionThree => (0x003b_c000, 4),
            #[cfg(loading_resident_calibration)]
            Self::Template(Target::Scratch) => (Target::Scratch.address(), 1),
            #[cfg(loading_resident_calibration)]
            Self::Template(Target::Direct(address)) => return destination.0 == address
                && address >= CACHE_BASE + TEMPLATE_START && address & 31 == 0 && bytes != 0
                && address.checked_add(bytes as u32).is_some_and(|end| end <= CACHE_BASE + TEMPLATE_START + TEMPLATE_BYTES),
        };
        destination.0 == base && bytes != 0 && bytes <= max_blocks * BLOCK_BYTES as usize
    }
}

extern "C" {
    fn xm1_loading_lookup_resource(section: ResourceSection) -> *const SectionDescriptor;
    #[cfg(not(loading_resident_indexed))]
    fn xm1_loading_read_indexed(block: u32, count: TransferBlocks, destination: Destination, set: ReadSet) -> i32;
    #[cfg(not(loading_resident_indexed))]
    fn xm1_loading_read_resource(block: u32, count: TransferBlocks, destination: Destination,
        progress: Option<unsafe extern "C" fn(u32)>, set: ReadSet) -> i32;
}

pub(super) struct IndexedReads {
    #[cfg(loading_resident_indexed)]
    owner: DmaReadOwner<NandReadPorts, NativeDestination>,
    #[cfg(loading_resident_calibration)]
    clock: &'static ClockBinding,
}

impl IndexedReads {
    pub(super) fn new(_clock: &'static ClockBinding) -> Self {
        Self {
            #[cfg(loading_resident_indexed)]
            owner: DmaReadOwner::new(unsafe { NandReadPorts::new(
                _clock, DrainContract::FujiMod3d90035d, KernelLeafContract::UncontendedRunnableTask,
            ) }),
            #[cfg(loading_resident_calibration)]
            clock: _clock,
        }
    }

    pub(super) fn command<'a>(&'a mut self, request: Request, transaction: Transaction<'a>) -> IndexedCommand<'a> {
        let _ = request;
        IndexedCommand {
            transaction,
            #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
            reads: self,
            #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
            deadline: request.deadline,
            #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
            failure: None,
        }
    }
}

pub(super) struct IndexedCommand<'a> {
    pub(super) transaction: Transaction<'a>,
    #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
    reads: &'a mut IndexedReads,
    #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
    deadline: Deadline,
    #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
    failure: Option<StorageFailure>,
}

#[cfg(any(loading_resident_indexed, loading_resident_calibration))]
pub(super) struct StorageFailure { failure: Failure, report: ReadReport, retention: Retention }

#[cfg(loading_resident_calibration)]
impl StorageFailure {
    pub(super) fn new(primary: PrimaryError, retention: Retention) -> Self {
        Self::with_failure(Failure::Primary { primary, cleanup: None }, retention)
    }

    fn with_failure(failure: Failure, retention: Retention) -> Self {
        Self {
            failure,
            report: ReadReport { bytes: ByteCount::new(0), bad_blocks: BlockCount::new(0).unwrap() },
            retention,
        }
    }
}

impl IndexedCommand<'_> {
    pub(super) fn failure(self) -> Option<ProducerCompletion> {
        #[cfg(any(loading_resident_indexed, loading_resident_calibration))]
        { self.failure.map(|f| ProducerCompletion::Failed { failure: f.failure, report: f.report, retention: f.retention }) }
        #[cfg(not(any(loading_resident_indexed, loading_resident_calibration)))]
        { None }
    }

    #[cfg(loading_resident_calibration)]
    pub(super) fn clock_now(&self) -> Instant { self.reads.clock.now() }
    #[cfg(loading_resident_calibration)]
    pub(super) fn deadline(&self) -> Deadline { self.deadline }
    #[cfg(loading_resident_calibration)]
    pub(super) fn live(&self) -> bool { self.clock_now() < self.deadline.instant() }
    #[cfg(loading_resident_calibration)]
    pub(super) fn failed(&self) -> bool { self.failure.is_some() }
    #[cfg(loading_resident_calibration)]
    pub(super) fn has_retained_storage(&self) -> bool {
        self.failure.as_ref().is_some_and(|failure| failure.retention != Retention::Released)
    }
    #[cfg(loading_resident_calibration)]
    pub(super) fn remember(&mut self, failure: StorageFailure) { self.failure.get_or_insert(failure); }

    #[cfg(loading_resident_calibration)]
    pub(super) fn scratch_release_failed(&mut self, raw: i32, error: CleanupError) {
        if let Some(failure) = self.failure.as_mut() {
            if let Failure::Primary { cleanup, .. } = &mut failure.failure { cleanup.get_or_insert(error); }
            failure.retention = Retention::HeldQuiescent;
            return;
        }
        let failure = match LowerStatus::new(raw) {
            Some(status) => Failure::Primary { primary: PrimaryError::Lower(status), cleanup: Some(error) },
            None => Failure::Cleanup(error),
        };
        self.remember(StorageFailure::with_failure(failure, Retention::HeldQuiescent));
    }

    #[cfg(loading_resident_calibration)]
    pub(super) unsafe fn read_template_blocks(&mut self, block: u32, count: u32, target: Target) -> i32 {
        unsafe { self.read(IndexedOperation::Template(target), block, TransferBlocks(count), Destination(target.address()), ReadSet::PageZeroSpare) }
    }

    #[cfg(not(loading_resident_indexed))]
    unsafe fn read(&mut self, operation: IndexedOperation, block: u32, count: TransferBlocks, destination: Destination, set: ReadSet) -> i32 {
        unsafe {
            match operation {
                IndexedOperation::FixedBlock => self.transaction.observe(Boundary::FixedBlock, [block, count.0, destination.0],
                    || xm1_loading_read_indexed(block, count, destination, set) as u32) as i32,
                IndexedOperation::SectionTwo | IndexedOperation::SectionThree => xm1_loading_read_resource(block, count, destination, None, set),
                #[cfg(loading_resident_calibration)]
                IndexedOperation::Template(target) => {
                    let address = Destination(target.address());
                    let raw = self.transaction.observe(Boundary::TemplateBlocks, [block, count.0, address.0],
                        || xm1_loading_read_indexed(block, count, address, set) as u32) as i32;
                    if let Some(status) = LowerStatus::new(raw) {
                        self.remember(StorageFailure::new(PrimaryError::Lower(status), Retention::Unproved));
                    }
                    raw
                }
                _ => xm1_loading_read_indexed(block, count, destination, set),
            }
        }
    }

    #[cfg(loading_resident_indexed)]
    unsafe fn read(&mut self, operation: IndexedOperation, block: u32, count: TransferBlocks, destination: Destination, set: ReadSet) -> i32 {
        let tag = match (operation, set) {
            (IndexedOperation::FixedBlock, _) => Boundary::FixedBlock,
            #[cfg(loading_resident_calibration)]
            (IndexedOperation::Template(_), _) => Boundary::TemplateBlocks,
            (_, ReadSet::PageZeroSpare) => Boundary::IndexedSpare,
            (_, ReadSet::PublishedTable) => Boundary::IndexedTable,
        };
        let outcome = &mut self.failure;
        let owner = &mut self.reads.owner;
        let deadline = self.deadline;
        self.transaction.observe(tag, [block, count.0, destination.0], || {
            let result = unsafe { Self::read_owned(owner, operation, block, count, destination, set, deadline) };
            let (failure, report, retention) = match result {
                ReadOutcome::Success { .. } => return 0,
                ReadOutcome::ReleasedFailure { failure, report, .. } => (failure, report, Retention::Released),
                ReadOutcome::HeldQuiescent { failure, report } => (failure, report, Retention::HeldQuiescent),
                ReadOutcome::UnprovedDma { failure, report } => (failure, report, Retention::Unproved),
            };
            let status = match failure {
                Failure::Primary { primary: PrimaryError::Lower(raw), .. } => raw.code(),
                Failure::Primary { primary: PrimaryError::Admission(AdmissionError::SkipBudget), .. } => -40,
                Failure::Primary { primary: PrimaryError::Admission(AdmissionError::BlockRange | AdmissionError::BufferLength), .. } => -30,
                Failure::Primary { primary: PrimaryError::Deadline(_), .. } => -3,
                _ => -255,
            };
            *outcome = Some(StorageFailure { failure, report, retention });
            status as u32
        }) as i32
    }

    #[cfg(loading_resident_indexed)]
    unsafe fn read_owned(owner: &mut DmaReadOwner<NandReadPorts, NativeDestination>, operation: IndexedOperation,
        block: u32, count: TransferBlocks, destination: Destination, set: ReadSet, deadline: Deadline) -> ReadOutcome<NativeDestination> {
        let plan = IndexedBlock::new(block).zip(BlockCount::new(count.0)).and_then(|(first, blocks)| {
            let classifier = match set {
                ReadSet::PageZeroSpare => BlockClassifier::PageZeroSpare,
                ReadSet::PublishedTable => BlockClassifier::PublishedTable,
            };
            ReadPlan::indexed(first, blocks, classifier).ok()
        });
        if let Some(plan) = plan {
            let bytes = plan.capacity_bytes();
            if operation.admits(destination, bytes) {
                return owner.read(plan, unsafe { NativeDestination::new(destination.0, bytes) }, deadline);
            }
        }
        ReadOutcome::ReleasedFailure {
            destination: unsafe { NativeDestination::new(0, 0) },
            report: ReadReport { bytes: ByteCount::new(0), bad_blocks: BlockCount::new(0).unwrap() },
            failure: Failure::Primary {
                primary: PrimaryError::Admission(if plan.is_none() { AdmissionError::BlockRange } else { AdmissionError::BufferLength }),
                cleanup: None,
            },
        }
    }
}

impl IndexedRead {
    unsafe fn execute(self, command: &mut IndexedCommand<'_>, operation: IndexedOperation) -> i32 {
        unsafe { command.read(operation, self.offset.0 >> BLOCK_SHIFT, self.count, self.destination, ReadSet::PageZeroSpare) }
    }
}

pub(super) unsafe fn fixed_block(command: &mut IndexedCommand<'_>) -> i32 {
    unsafe { command.read(IndexedOperation::FixedBlock, 0xd9, TransferBlocks(0), Destination(0x0290_c800), ReadSet::PublishedTable) }
}

pub(super) unsafe fn section(command: &mut IndexedCommand<'_>, section: ResourceSection) -> i32 {
    unsafe {
        let descriptor = xm1_loading_lookup_resource(section);
        if descriptor.is_null() {
            // Stock holds the loader at a missing resource descriptor.
            loop {}
        }
        let offset = descriptor.wrapping_byte_add(offset_of!(SectionDescriptor, offset)).cast::<FlashOffset>().read_volatile();
        let bytes = descriptor.wrapping_byte_add(offset_of!(SectionDescriptor, flash_bytes)).cast::<u32>().read_volatile();
        let destination = descriptor.wrapping_byte_add(offset_of!(SectionDescriptor, destination)).cast::<Destination>().read_volatile();
        let blocks = TransferBlocks(bytes.wrapping_add(BLOCK_BYTES - 1) >> BLOCK_SHIFT);
        let operation = match section {
            ResourceSection::Two => IndexedOperation::SectionTwo,
            ResourceSection::Three => IndexedOperation::SectionThree,
        };
        command.read(operation, offset.0 >> BLOCK_SHIFT, blocks, destination, ReadSet::PublishedTable)
    }
}

pub(super) unsafe fn auxiliary(command: &mut IndexedCommand<'_>, raw: u32) -> i32 {
    let Some(selection) = Selection::<3>::new(raw) else { return INVALID_SELECTION };
    unsafe {
        if ACTIVE_AUXILIARY.read_volatile() == raw { return 0; }
        let status = AUXILIARY_ROWS.wrapping_add(selection.0).read_volatile().execute(command, IndexedOperation::Auxiliary);
        if status == 0 { ACTIVE_AUXILIARY.write_volatile(raw); }
        status
    }
}

pub(super) unsafe fn overlay(command: &mut IndexedCommand<'_>, raw: u32) -> i32 {
    let Some(selection) = Selection::<7>::new(raw) else { return INVALID_SELECTION };
    unsafe { OVERLAY_ROWS.wrapping_add(selection.0).read_volatile().execute(command, IndexedOperation::Overlay) }
}

pub(super) unsafe fn region(command: &mut IndexedCommand<'_>, raw: u32) -> i32 {
    let Some(selection) = Selection::<35>::new(raw) else { return INVALID_SELECTION };
    unsafe {
        let font = REGION_FONTS.wrapping_add(selection.0).read_volatile();
        if ACTIVE_FONT.read_volatile() != font {
            let Some(index) = Selection::<3>::new(font) else { return INVALID_SELECTION };
            let row = FONT_ROWS.wrapping_add(index.0);
            if row.wrapping_byte_add(offset_of!(FontRead, enabled)).cast::<u32>().read_volatile() != 0 {
                let status = row.cast::<IndexedRead>().read_volatile().execute(command, IndexedOperation::Font);
                // The stock font cache records the attempted selection on failure too.
                ACTIVE_FONT.write_volatile(font);
                if status != 0 { return status; }
            }
        }
        REGION_ROWS.wrapping_add(selection.0).read_volatile().execute(command, IndexedOperation::Region)
    }
}
