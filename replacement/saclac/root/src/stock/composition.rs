#![cfg(target_arch = "arm")]

use core::{cell::RefCell, convert::Infallible, mem::MaybeUninit, ptr::{addr_of, addr_of_mut}};
use xm1_kernel::{Context, SlotTable};
use xm1_saclac_calc::{adjust::motion::state::MotionState, scene_recognition::SceneRecognition};
use xm1_saclac_imaging::stock::StockIsp;
use xm1_saclac_interface::{calc::SharedAddress, stock::{self as wire, StockCallbackWord}, Completed, Message};
#[cfg(not(xm1_c1))] use xm1_saclac_peers::EmulatorOnly; #[cfg(xm1_c1)] use xm1_saclac_peers::{AttachedLens, C1LensSource, LenslessAccess, ATTACHED_LENS};
use xm1_saclac_profile_geometry::{controller::ProfileGeometry, stock::StockTables};
use xm1_saclac_profile_records::stock::{Stock, StockMemory};
use xm1_saclac_search_bindings::RecordBinding;
use xm1_saclac_shared::{in_place::{elements, project, InPlaceCell, Readiness}, place_field, place_fields, stock::{Guest, Machine}};
use xm1_shot_sequence::shot_ports::ShotPorts;
use crate::{command_source::CommandSource, exposure_memory::ExposurePlacement, exposure_services::ExposureState, geometry::GeometryBindings, peer_context::Poster, peer_services::Peers, runtime::Runtime, services::Services, shot_services::{self, Libraries}, stages::KernelExclusion};
use super::{callbacks as cb, geometry::Memory as GeometryMemory, stages::StageMemory, statistics::NativeDelivery};

#[cfg(not(xm1_c1))] type Peer = Peers<'static, Guest, SlotTable, EmulatorOnly>; #[cfg(xm1_c1)] type Peer = Peers<'static, Guest, SlotTable, LenslessAccess<C1LensSource<Guest>, { matches!(ATTACHED_LENS, AttachedLens::WithoutPhoto) }>>;
type Isp = StockIsp<KernelExclusion<'static, SlotTable>>;
type Geometry = ProfileGeometry<GeometryMemory<Guest>, GeometryBindings<Guest, Peer, Isp>, StockTables>;
type Placement = ExposurePlacement<'static>;
type External = Libraries<'static, Guest, StockMemory, Stock, Peer, Isp, StockTables, Placement, Peer>;
type ShotMemory = super::shot::ShotMemory<'static, Guest>;
type Shot = ShotPorts<ShotMemory, External>;
type Root = Runtime<'static, Guest, StockMemory, Stock, Peer, Isp, StockTables, ShotMemory, External, Placement, NativeDelivery>;

const _: () = {
    const fn check_cell<T>(old_size: usize) {
        assert!(InPlaceCell::<T>::VALUE_OFFSET == 4);
        assert!(core::mem::size_of::<InPlaceCell<T>>() == old_size);
    }

    check_cell::<Shot>(9540);
    check_cell::<Services<Guest, StockMemory, Stock, Peer>>(2816);
    check_cell::<xm1_saclac_calc::exposure::context::ExposureContext>(6572);
    check_cell::<crate::measurement_runtime::MeasurementRuntime<'static, Guest, StockMemory, Stock, Peer, Isp, StockTables, ShotMemory, External>>(10888);
};

// Every address lent to a peer comes from immovable factory storage or a declared shared ABI block.
struct Owner {
    poster: Poster<SlotTable>,
    services: InPlaceCell<Services<Guest, StockMemory, Stock, Peer>>,
    geometry: InPlaceCell<Geometry>,
    recognition: &'static RefCell<SceneRecognition>,
    exposure: ExposureState,
    placement: InPlaceCell<Placement>,
    subjects: InPlaceCell<crate::shot_subjects::Workspace>,
    capture: InPlaceCell<crate::shot_capture_workspace::Workspace>,
    motion: InPlaceCell<Option<MotionState>>,
    live_record: RecordBinding,
    s1_record: RecordBinding,
    shot: InPlaceCell<Shot>,
    root: Root,
}

static mut OWNER: MaybeUninit<Owner> = MaybeUninit::zeroed();
static READY: Readiness = Readiness::empty();
static mut RECOGNITION: RefCell<SceneRecognition> = RefCell::new(SceneRecognition::new());
/// The statistics task copies its 0x414-byte result here (0x0102ff04's copy to the address a
/// 0x4002/0x4004 notice carries); only Root reads it, through `statistics_results::ResultBuffer`.
/// Exported so the payload contract binds the notice's pointer word to this symbol in each link.
#[no_mangle]
static mut XM1_SACLAC_ROOT_STATISTICS_RESULTS: [u32; xm1_saclac_interface::statistics::RESULTS_BYTES / 4] =
    [0; xm1_saclac_interface::statistics::RESULTS_BYTES / 4];

macro_rules! word {
    ($function:path) => { StockCallbackWord($function as *const () as u32) };
}

fn initialize_shot_callbacks(slot: &mut MaybeUninit<shot_services::Callbacks<'static>>) {
    unsafe {
        let _ = |value: &shot_services::Callbacks<'_>| {
            use shot_services::*;
            let Callbacks {
                exposure: crate::exposure_services::Callbacks { evaluation: _, correction: _ },
                calculation: _, statistics: _, capture_selection_hook: _,
                capture_calculations: CaptureCalculationCallbacks { first: _, second: _, third: _, fourth: _, area_evaluation: _ },
                moves: LensMoveCallbacks { finish_relative: _, finish_absolute: _, capture_relative: _, capture_absolute: _ },
                capture_statistics: CaptureStatisticsCallbacks { setup: _, setting: _, primary_setting: _ },
                measurement: MeasurementCallbacks { finished: _, ready: _, transferred: _ },
                capture_image: CaptureImageCallbacks { end: _, outputs: _, readout: _, delivery: _, complete: _, notice: _, command_c: _, command_28: _ },
                pipeline: PipelineCallbacks { raw_calculated: _, tone_calculated: _, gradation_calculated: _, raw_checked: _,
                    frame_prepared: _, tone_progress: _, tone_finished: _, output: _, commit: _, statistics: _,
                    statistics_commit: _, statistics_progress: _, progress_gate: _ },
            } = value;
        };
        place_fields!(place_field!(slot, exposure);
            evaluation = word!(cb::xm1_saclac_root_exposure_evaluated),
            correction = word!(cb::xm1_saclac_root_exposure_corrected));
        place_fields!(slot;
            calculation = word!(cb::xm1_saclac_root_calculated),
            statistics = word!(cb::xm1_saclac_root_exposure_statistics),
            capture_selection_hook = StockCallbackWord(xm1_power_lifecycle::record_task43_selection_publish::selection_hook()));
        let calculations = place_field!(slot, capture_calculations);
        place_fields!(calculations;
            first = word!(cb::xm1_saclac_root_capture_first),
            second = word!(cb::xm1_saclac_root_capture_second),
            third = word!(cb::xm1_saclac_root_capture_third),
            fourth = word!(cb::xm1_saclac_root_capture_fourth));
        let evaluation = elements(place_field!(calculations, area_evaluation));
        evaluation[0].write(word!(cb::xm1_saclac_root_area_evaluated));
        evaluation[1].write(word!(cb::xm1_saclac_root_area_refined));
        place_fields!(place_field!(slot, moves);
            finish_relative = word!(cb::xm1_saclac_root_finish_lens_relative),
            finish_absolute = word!(cb::xm1_saclac_root_finish_lens_absolute),
            capture_relative = word!(cb::xm1_saclac_root_capture_lens_relative),
            capture_absolute = word!(cb::xm1_saclac_root_capture_lens_absolute));
        place_fields!(place_field!(slot, capture_statistics);
            setup = word!(cb::xm1_saclac_root_capture_statistics_setup),
            setting = word!(cb::xm1_saclac_root_capture_statistics_setting),
            primary_setting = word!(cb::xm1_saclac_root_primary_statistics_setting));
        place_fields!(place_field!(slot, measurement);
            finished = word!(cb::xm1_saclac_root_measurement_finished),
            ready = word!(cb::xm1_saclac_root_measurement_ready),
            transferred = word!(cb::xm1_saclac_root_measurement_transferred));
        place_fields!(place_field!(slot, capture_image);
            end = word!(cb::xm1_saclac_root_primary_end),
            outputs = word!(cb::xm1_saclac_root_primary_output),
            readout = word!(cb::xm1_saclac_root_primary_readout),
            delivery = word!(cb::xm1_saclac_root_primary_delivery),
            complete = word!(cb::xm1_saclac_root_primary_complete),
            notice = word!(cb::xm1_saclac_root_primary_notice),
            command_c = word!(cb::xm1_saclac_root_command_c_finished),
            command_28 = word!(cb::xm1_saclac_root_command_28_finished));
        place_fields!(place_field!(slot, pipeline);
            raw_calculated = word!(cb::xm1_saclac_root_pipeline_raw_calculated),
            tone_calculated = word!(cb::xm1_saclac_root_pipeline_tone_calculated),
            gradation_calculated = word!(cb::xm1_saclac_root_pipeline_gradation_calculated),
            raw_checked = word!(cb::xm1_saclac_root_pipeline_raw_checked),
            frame_prepared = word!(cb::xm1_saclac_root_pipeline_frame_finished),
            tone_progress = word!(cb::xm1_saclac_root_pipeline_tone_progress),
            tone_finished = word!(cb::xm1_saclac_root_pipeline_tone_finished),
            output = word!(cb::xm1_saclac_root_pipeline_output_finished),
            commit = word!(cb::xm1_saclac_root_pipeline_commit_finished),
            statistics = word!(cb::xm1_saclac_root_pipeline_statistics_finished),
            statistics_commit = word!(cb::xm1_saclac_root_pipeline_statistics_committed),
            statistics_progress = word!(cb::xm1_saclac_root_pipeline_statistics_progress),
            progress_gate = &super::statistics::PIPELINE_PROGRESS);
    }
}

#[inline(never)]
unsafe fn initialize(marker: &'static u32) -> &'static Root {
    let _ = |value: &Owner| {
        let Owner { poster: _, services: _, geometry: _, recognition: _, exposure: _, placement: _, subjects: _,
            capture: _, motion: _, live_record: _, s1_record: _, shot: _, root: _ } = value;
    };
    let owner = unsafe { READY.initialize::<_, Infallible>(addr_of_mut!(OWNER), |owner| {
        macro_rules! field {
            ($name:ident) => { project(addr_of_mut!((*owner).$name)) };
        } #[cfg(not(xm1_c1))]
        let lens = EmulatorOnly::new(marker).expect("root image requires emulator lens admission"); #[cfg(xm1_c1)] let lens = LenslessAccess::new(marker, C1LensSource { 0: Guest }).expect("c1 root image requires its lens mark");
        field!(poster).write(Poster::new(SlotTable));
        let poster = &*addr_of!((*owner).poster);
        let peers = |slot: &mut MaybeUninit<Peer>| Peers::initialize(slot, poster, Guest, lens,
            word!(cb::xm1_saclac_root_adjustment_synchronized),
            word!(cb::xm1_saclac_root_lens_synchronized),
            word!(cb::xm1_saclac_root_subject_selected));
        InPlaceCell::initialize(field!(services), |slot| Services::initialize(slot, peers, super::round_callbacks::callbacks()));
        InPlaceCell::initialize(field!(geometry), |slot| {
            ProfileGeometry::initialize_storage(slot, GeometryMemory(Guest), |slot| { if let Some(GeometryBindings { stages: crate::stages::StageDriver { arguments: _, machine: _, isp: StockIsp { exclusion: KernelExclusion(_) } }, peers: _ }) = None::<&GeometryBindings<Guest, Peer, Isp>> {}
                let stages = place_field!(slot, stages);
                place_fields!(stages; arguments = StageMemory, machine = Guest);
                place_field!(place_field!(place_field!(stages, isp), exclusion), 0).write(poster.kernel());
                peers(place_field!(slot, peers));
            }, StockTables);
        });
        let recognition = &*addr_of!(RECOGNITION);
        field!(recognition).write(recognition);
        ExposureState::initialize(field!(exposure));
        InPlaceCell::initialize(field!(subjects), crate::shot_subjects::Workspace::initialize);
        InPlaceCell::initialize(field!(capture), crate::shot_capture_workspace::Workspace::initialize);
        InPlaceCell::initialize(field!(motion), |slot| { slot.write(None); });
        let no_record = wire::record_handle_from_a2(u32::MAX);
        RecordBinding::initialize(field!(live_record), no_record);
        RecordBinding::initialize(field!(s1_record), no_record);

        let services = &*addr_of!((*owner).services);
        let geometry = &*addr_of!((*owner).geometry);
        let exposure = &*addr_of!((*owner).exposure);
        let live_record = &*addr_of!((*owner).live_record);
        let s1_record = &*addr_of!((*owner).s1_record);
        InPlaceCell::initialize(field!(placement), |slot| ExposurePlacement::initialize(slot, &exposure.context).expect("guest exposure address"));
        let placement = &*addr_of!((*owner).placement);
        InPlaceCell::initialize(field!(shot), |slot| { if let Some(super::shot::ShotMemory(_, _)) = None::<&ShotMemory> {} if let Some(Libraries { services: _, geometry: _, recognition: _, placement: _, exposure: _, peers: _, record: _, live_search_record: _, subjects: _, capture: _, motion: _, callbacks: _ }) = None::<&External> {}
            ShotPorts::initialize(slot, |slot| place_fields!(slot; 0 = Guest, 1 = &exposure.context), |slot| {
                place_fields!(slot; services = services, geometry = geometry, recognition = recognition, placement = placement,
                    exposure = exposure, record = no_record, live_search_record = live_record,
                    subjects = &*addr_of!((*owner).subjects), capture = &*addr_of!((*owner).capture), motion = &*addr_of!((*owner).motion));
                peers(place_field!(slot, peers));
                initialize_shot_callbacks(place_field!(slot, callbacks));
            });
        });
        let shot = &*addr_of!((*owner).shot);
        let results = SharedAddress(addr_of_mut!(XM1_SACLAC_ROOT_STATISTICS_RESULTS) as u32);
        Runtime::initialize(field!(root), services, geometry, recognition, placement, shot, live_record, s1_record,
            crate::runtime::Callbacks {
                root: crate::root_utilities::Callbacks { lens_status: word!(cb::xm1_saclac_root_lens_status) },
                live: crate::live_router_ports::Callbacks { lens_corrected: word!(cb::xm1_saclac_root_lens_corrected) },
            }, results, NativeDelivery);
        Ok(())
    }) }.unwrap();
    &owner.root
}

pub(super) fn area_services() -> (&'static InPlaceCell<Services<Guest, StockMemory, Stock, Peer>>, &'static InPlaceCell<Geometry>) {
    match xm1_kernel::Kernel::new(SlotTable).context() {
        Context::Task(context) if context.id().get() == 43 => {}
        _ => panic!("completion areas require task43"),
    }
    let owner = unsafe { READY.get(addr_of!(OWNER)) }.expect("completion before root initialization");
    (&owner.services, &owner.geometry)
}

/// Only task43 owns the aggregate; callback tasks post without borrowing it.
// `owner-compare capture-plan` binds the call to `initialize` inside this function.
#[inline(never)]
pub fn dispatch(event: u32, parameters: &[u8], marker: &'static u32) -> i32 {
    match xm1_kernel::Kernel::new(SlotTable).context() {
        Context::Task(context) if context.id().get() == 43 => {}
        _ => panic!("root dispatch requires task43"),
    }
    let root = if let Some(owner) = unsafe { READY.get(addr_of!(OWNER)) } {
        &owner.root
    } else {
        unsafe { initialize(marker) }
    };
    let code = u8::try_from(event).expect("saclac event code");
    let dispatch = if let Some(kind) = wire::command(code) {
        Guest.with_command(kind, |command| root.dispatch(Message::Command(command)))
    } else if let Some(completion) = wire::completion(code) {
        root.dispatch(Message::Completed(Completed { completion, parameters: wire::parameters(parameters) }))
    } else {
        Guest.enter(super::FAULT, &[]);
        return 0;
    };
    match dispatch.outcome {
        xm1_saclac_controllers::root::Outcome::Complete => 3,
        xm1_saclac_controllers::root::Outcome::Pending => 1,
        xm1_saclac_controllers::root::Outcome::Inactive => 2,
        xm1_saclac_controllers::root::Outcome::Fault => 0,
    }
}

#[cfg(saclac_qualification)]
pub mod qualification;
