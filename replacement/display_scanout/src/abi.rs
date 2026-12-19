use core::ptr::{read_volatile,write_volatile};
use calibration_liveview::{CalibrationByte,CalibrationOffset,InitializedCalibrationBase};
use crate::{Bank,Engine,EngineState,Error,Hardware,Register,commit,scheduler,shadow,timing};
use crate::{layout as stock,progress,publication_edge as publish};

#[cfg(not(feature = "library"))]
extern "C" {
    fn scanout_enter_critical()->u32;
    fn scanout_leave_critical(token:u32);
    fn scanout_yield(value:u32);
    fn scanout_irq_configure(source:u32,handler:u32,handle:*mut u32)->i32;
    fn scanout_irq_release(handle:u32)->i32;
}
#[cfg(feature = "library")]
mod owned_primitives {
    unsafe extern "C" {
        fn xm1_power_interrupt_lock() -> u32;
        fn xm1_power_interrupt_unlock(token: u32);
        fn xm1_power_task_delay(ticks: u32) -> i32;
        fn xm1_power_owned_callback_register(word: u32, shape: u32) -> i32;
        fn xm1_power_timer_irq_attach(source: u32, handler: u32, output: *mut u32) -> i32;
        fn xm1_power_timer_release_handle(handle: u32) -> i32;
    }
    pub(super) unsafe fn scanout_enter_critical() -> u32 { unsafe { xm1_power_interrupt_lock() } }
    pub(super) unsafe fn scanout_leave_critical(token: u32) { unsafe { xm1_power_interrupt_unlock(token); } }
    pub(super) unsafe fn scanout_yield(value: u32) { unsafe { let _ = xm1_power_task_delay(value); } }
    pub(super) unsafe fn scanout_irq_configure(source: u32, handler: u32, output: *mut u32) -> i32 {
        let registered = unsafe { xm1_power_owned_callback_register(handler, crate::panel_device::COMPLETION_SHAPE) };
        if registered != 0 { return registered; }
        unsafe { xm1_power_timer_irq_attach(source, handler, output) }
    }
    pub(super) unsafe fn scanout_irq_release(handle: u32) -> i32 { unsafe { xm1_power_timer_release_handle(handle) } }
}
#[cfg(feature = "library")]
use owned_primitives::*;
/// `waiting` is the engine whose capture wait the device reports to the progress words.
struct Device { immediate:Option<Engine>,force_clear:Option<Engine>,waiting:Option<Engine> }
impl Device {fn plain()->Self{Self{immediate:None,force_clear:None,waiting:None}}}
#[inline(always)]
fn register_address(register:Register)->usize{let base=match register.bank{Bank::Scanout=>0xfff6b000,Bank::Timing=>0xfff6a000,Bank::Formatter=>0xfff69000};base+register.engine.index()*0x3000+usize::from(register.offset)}
impl Hardware for Device {
    #[inline(always)]
    fn read(&mut self,register:Register)->u32{let value=unsafe{stock::word(register_address(register))};if register.bank==Bank::Timing&&register.offset==0x30{progress::timing_status(value);}value}
    #[inline(always)]
    fn write(&mut self,register:Register,value:u32){unsafe{if register.bank==Bank::Timing{if self.immediate==Some(register.engine)&&register.offset==0x34{stock::put_word(stock::timing_base(register.engine)+0x50,value);}if self.force_clear==Some(register.engine)&&register.offset==0{stock::put_word(stock::timing_base(register.engine)+0x14,0);}}stock::put_word(register_address(register),value);}}
    fn enter_critical(&mut self)->u32{unsafe{scanout_enter_critical()}}
    fn leave_critical(&mut self,token:u32){unsafe{scanout_leave_critical(token);}}
    fn yield_zero(&mut self){unsafe{scanout_yield(0);}}
    fn timer_count(&mut self)->Option<u32>{Some(unsafe{read_volatile(0xfff91000 as *const u32)})}
    fn observe_wait(&mut self,event:crate::WaitEvent){if let Some(engine)=self.waiting{progress::wait(engine,event);}}
}
/// The fixed-bank image publishes a branch to each export at its stock entry; its registrations name those entries.
fn registered(export:*const (),stock:u32)->u32{if cfg!(feature="fixed_bank"){stock}else{export as u32}}
fn handler_address(handler:scheduler::Handler)->u32{match handler{scheduler::Handler::TimingZero=>registered(xm1_scanout_isr_zero as *const (),0x6c70e4),scheduler::Handler::TimingOne=>registered(xm1_scanout_isr_one as *const (),0x6c6eb0)}}
impl scheduler::Irq for Device {
    fn configure(&mut self,source:scheduler::IrqSource,handler:scheduler::Handler)->Result<scheduler::Handle,scheduler::IrqError>{let mut handle=0;let result=unsafe{scanout_irq_configure(source as u32,handler_address(handler),&mut handle)};progress::isr_registered(result);if result==0{Ok(scheduler::Handle(handle))}else{Err(scheduler::IrqError(result))}}
    fn release(&mut self,handle:scheduler::Handle)->Result<(),scheduler::IrqError>{let result=unsafe{scanout_irq_release(handle.0)};if result==0{Ok(())}else{Err(scheduler::IrqError(result))}}
}
struct StockScheduler;
fn irq_cell(handler:scheduler::Handler)->usize{match handler{scheduler::Handler::TimingZero=>0x917ed4,scheduler::Handler::TimingOne=>0x917ed0}}
fn slot_cell(list:scheduler::List,slot:scheduler::SlotIndex)->usize{(match list{scheduler::List::Persistent=>0x917ee4,scheduler::List::OneShot=>0x917f24})+slot.index()*16}
impl scheduler::SchedulerState for StockScheduler {
    fn irq_handle(&self,handler:scheduler::Handler)->scheduler::Handle{scheduler::Handle(unsafe{stock::word(irq_cell(handler))})}
    fn set_irq_handle(&self,handler:scheduler::Handler,value:scheduler::Handle){unsafe{stock::put_word(irq_cell(handler),value.0);}}
    fn next_handle(&self)->scheduler::Handle{scheduler::Handle(unsafe{stock::word(0x917ed8)})}
    fn set_next_handle(&self,value:scheduler::Handle){unsafe{stock::put_word(0x917ed8,value.0);}}
    fn activity(&self)->scheduler::Activity{if unsafe{stock::word(0x917edc)}==0{scheduler::Activity::Inactive}else{scheduler::Activity::Active}}
    fn set_activity(&self,value:scheduler::Activity){unsafe{stock::put_word(0x917edc,match value{scheduler::Activity::Inactive=>0,scheduler::Activity::Active=>1});}}
    fn phase_count(&self)->scheduler::PhaseCount{scheduler::PhaseCount(unsafe{stock::word(0x917ee0)})}
    fn set_phase_count(&self,value:scheduler::PhaseCount){unsafe{stock::put_word(0x917ee0,value.0);}}
    fn slot_handle(&self,list:scheduler::List,slot:scheduler::SlotIndex)->scheduler::Handle{scheduler::Handle(unsafe{stock::word(slot_cell(list,slot))})}
    fn set_slot_handle(&self,list:scheduler::List,slot:scheduler::SlotIndex,value:scheduler::Handle){unsafe{stock::put_word(slot_cell(list,slot),value.0);}}
    fn slot_order(&self,list:scheduler::List,slot:scheduler::SlotIndex)->scheduler::Order{scheduler::Order(unsafe{stock::word(slot_cell(list,slot)+4)})}
    fn set_slot_order(&self,list:scheduler::List,slot:scheduler::SlotIndex,value:scheduler::Order){unsafe{stock::put_word(slot_cell(list,slot)+4,value.0);}}
    fn slot_callback(&self,list:scheduler::List,slot:scheduler::SlotIndex)->Option<scheduler::CallbackId>{scheduler::CallbackId::new(unsafe{stock::word(slot_cell(list,slot)+8)})}
    fn set_slot_callback(&self,list:scheduler::List,slot:scheduler::SlotIndex,value:Option<scheduler::CallbackId>){unsafe{stock::put_word(slot_cell(list,slot)+8,value.map_or(0,scheduler::CallbackId::get));}}
    fn slot_phase(&self,list:scheduler::List,slot:scheduler::SlotIndex)->scheduler::SlotPhase{scheduler::SlotPhase(unsafe{stock::word(slot_cell(list,slot)+12)})}
    fn set_slot_phase(&self,list:scheduler::List,slot:scheduler::SlotIndex,value:scheduler::SlotPhase){unsafe{stock::put_word(slot_cell(list,slot)+12,value.0);}}
}
struct Invoke;
impl scheduler::Callbacks<Device,StockScheduler> for Invoke {
    fn invoke(&mut self,callback:scheduler::CallbackId,_scheduler:&scheduler::Scheduler<StockScheduler>,_hardware:&mut Device){unsafe{let call:unsafe extern "C" fn()=core::mem::transmute(callback.get() as usize);call();}}
}
struct RegistrationOutput{packet:*mut u32,output:*mut u32}
impl scheduler::RegistrationObserver for RegistrationOutput {
    fn output(&mut self,handle:scheduler::Handle){unsafe{write_volatile(self.output,handle.0);}}
    fn phase(&mut self,phase:scheduler::Phase){if !self.packet.is_null(){unsafe{write_volatile(self.packet.add(3),phase.word());}}}
}
#[inline(never)]
unsafe fn drain_completions(engine: Engine) -> i32 {
    let base = stock::runtime_base(engine);
    let end = base + if cfg!(feature = "defect_skipped_drain") { 0x3c } else { 0x54 };
    let mut slot = base + 0x24;
    while slot != end {
        let callback = stock::word(slot);
        if callback != 0 {
            stock::put_word(slot, 0);
            let call: unsafe extern "C" fn() = core::mem::transmute(callback as usize);
            call();
        }
        slot += 4;
    }
    0
}
struct Registration;
impl commit::Registration for Registration {
    fn register_commit(&mut self,engine:Engine,state:&mut EngineState)->i32{unsafe{
        publish::captured(engine,state);
        let output=(stock::runtime_base(engine)+0x14) as *mut u32;
        let result=match engine{
            Engine::Zero=>{let request=scheduler::RegistrationRequest{callback:scheduler::CallbackId::new(registered(xm1_scanout_commit_zero as *const (),0x6cb0c4)),retention:scheduler::Retention::PersistentActive,order:scheduler::Order(1),phase:scheduler::Phase::Zero};let mut handle=scheduler::Handle(0);let mut observer=RegistrationOutput{packet:core::ptr::null_mut(),output};scheduler::Scheduler::new(StockScheduler).register_source_observed(request,&mut handle,selected_handler,&mut Device::plain(),&mut observer).map_or_else(|error|error.stock_code(),|()|0)}
            Engine::One=>scanout_irq_configure(14,registered(xm1_scanout_commit_one as *const (),0x6cb0d8),output),
        };
        progress::commit_registered(result);
        state.runtime=stock::load_runtime(engine);result
    }}
}
struct CalibrationInput;
impl timing::CalibrationRead for CalibrationInput {
    fn read_byte(&mut self,offset:CalibrationOffset)->CalibrationByte{unsafe{let pointer=read_volatile(0x96ca50 as *const *mut u8);let cache=InitializedCalibrationBase::from_initialized_base(core::ptr::NonNull::new_unchecked(pointer));cache.read_byte(offset)}}
}
fn selected_handler()->scheduler::Handler{scheduler::Handler::from_selector(unsafe{stock::word(0x942a4c)})}
#[inline(always)]
fn engine(value:u32)->Result<Engine,Error>{Engine::parse(value).ok_or(Error::InvalidArgument)}
#[inline(always)]
fn group(value:u32)->Result<shadow::Group,Error>{shadow::Group::parse(value).ok_or(Error::InvalidArgument)}
fn status(value:Result<(),Error>)->i32{value.map_or_else(Error::stock,|()|0)}
fn request(callback:u32,retention:u32,order:u32,phase:u32)->scheduler::RegistrationRequest{scheduler::RegistrationRequest{callback:scheduler::CallbackId::new(callback),retention:scheduler::Retention::from_stock(retention),order:scheduler::Order(order),phase:scheduler::Phase::from_stock(phase)}}
// A bank links the fixed-bank build beside the library build that power services carry: the
// fixed-bank build exports the twelve entries published at stock addresses, the library build
// the rest, so each symbol has one definition.
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_item_configuration(e:u32,g:u32,item:u32,value:u32)->i32{let _progress=progress::Scope::enter(progress::Entry::ItemConfiguration);status((||{let mut state=stock::StockShadow(engine(e)?);let group=group(g)?;let item=shadow::Item::parse(item).ok_or(Error::InvalidArgument)?;shadow::item_configuration(&mut state,group,item,shadow::ItemConfiguration(value));Ok(())})())}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_range_packet(e:u32,g:u32,item:u32,packet:*const u8)->i32{let _progress=progress::Scope::enter(progress::Entry::RangePacket);status((||{let mut state=stock::StockShadow(engine(e)?);let group=group(g)?;let item=shadow::Item::parse(item).ok_or(Error::InvalidArgument)?;let half=|offset|u16::from_le_bytes([read_volatile(packet.add(offset)),read_volatile(packet.add(offset+1))]);let parsed=shadow::RangePacket{first:half(0),second:half(2),first_dimension:half(4),padding_limit:half(6),second_dimension:half(8),opacity:read_volatile(packet.add(10))};shadow::range_packet(&mut state,group,item,parsed);Ok(())})())}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_range_enabled(e:u32,g:u32,item:u32,value:u32)->i32{let _progress=progress::Scope::enter(progress::Entry::RangeEnabled);status((||{let engine=engine(e)?;if stock::byte(stock::runtime_base(engine)+0x54)==0{return Err(Error::Uninitialized);}let group=group(g)?;let item=shadow::ItemSelection::parse(item).ok_or(Error::InvalidArgument)?;let storage=if stock::byte(0x916610)==0{shadow::MaskStorage::Saved}else{shadow::MaskStorage::Alternate};shadow::range_enabled(&mut stock::StockShadow(engine),group,item,storage,value==1)})())}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_group_options(e:u32,g:u32,packet:*const u32)->i32{let _progress=progress::Scope::enter(progress::Entry::GroupOptions);status((||{let mut state=stock::StockShadow(engine(e)?);let group=group(g)?;let options=shadow::GroupOptions{control:read_volatile(packet),format:if group==shadow::Group::Second{read_volatile(packet.add(1))}else{0},origin:read_volatile(packet.add(2)),first_selector:read_volatile(packet.add(3)),second_selector:read_volatile(packet.add(4))};shadow::group_options(&mut state,group,options);Ok(())})())}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_blank(e:u32,packet:*const u8)->i32{let _progress=progress::Scope::enter(progress::Entry::Blank);status((||{let engine=engine(e)?;if stock::byte(stock::runtime_base(engine)+0x54)==0{return Err(Error::Uninitialized);}shadow::blank(&mut stock::StockShadow(engine),shadow::Blanking{selector:read_volatile(packet),color:[read_volatile(packet.add(1)),read_volatile(packet.add(2)),read_volatile(packet.add(3))]})})())}
/// The handler-panic control (`-c1-panic-handler`, never shipped): the first commit at or after the
/// terminal-event kernel tick (`saclac` `c1::TERMINAL_EVENT_TICK`; the core-0 tick word read through
/// its uncached alias) panics in the scanout interrupt, through the bank's panic handler.
#[cfg(xm1_c1_panic_handler)]
const TERMINAL_EVENT_TICK: u32 = 880;
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_commit(e:u32)->i32 {
    let _progress = progress::Scope::enter(progress::Entry::Commit);
    commit_engine(e)
}

unsafe fn commit_engine(e:u32)->i32 {
    #[cfg(xm1_c1_panic_handler)]
    if read_volatile(0x400c_0800 as *const u32) >= TERMINAL_EVENT_TICK {
        panic!("C1 terminal-event control: handler panic");
    }
    let engine = match engine(e) { Ok(engine) => engine, Err(error) => return error.stock() };
    let flag = stock::runtime_base(engine) + 12;
    if stock::word(flag) == 1 { apply_pending(engine, flag); }
    drain_completions(engine)
}

/// The commit path's pending state in `xm1_trace_wire::display_storage`, zeroed on each use.
#[cfg(xm1_display_storage)]
mod storage {
    use core::sync::atomic::{AtomicU32, Ordering};
    use xm1_trace_wire::display_storage as layout;
    use crate::{Engine, layout::PendingCommit};
    const _: () = assert!(core::mem::size_of::<PendingCommit>() <= layout::PENDING_SLOT as usize);
    const _: () = assert!(core::mem::align_of::<PendingCommit>() <= 8);
    unsafe fn zeroed<T>(address: u32) -> &'static mut T {
        let slot = address as usize as *mut T;
        core::ptr::write_bytes(slot, 0, 1);
        &mut *slot
    }
    /// Runs `f` on `engine`'s pending slot, or returns `None` when a commit it preempted holds it.
    /// The busy word's exchange is ldrex/strex, as stock loader A's lock helper 0x427d4.
    pub(super) unsafe fn with_pending<R>(engine: Engine, f: impl FnOnce(&mut PendingCommit) -> R) -> Option<R> {
        let busy = &*((layout::PENDING_BUSY + 4 * engine.index() as u32) as usize as *const AtomicU32);
        if busy.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() { return None; }
        let result = f(zeroed(layout::PENDING + layout::PENDING_SLOT * engine.index() as u32));
        busy.store(0, Ordering::Release);
        Some(result)
    }
}

/// With `xm1_display_storage`, a commit that preempts another on the same engine leaves the
/// pending flag set for the next commit and counts the skip (`display_progress::PENDING_SKIPS`).
#[inline(never)]
unsafe fn apply_pending(engine: Engine, flag: usize) {
    #[cfg(xm1_display_storage)]
    if storage::with_pending(engine, |state| apply_pending_in(engine, flag, state)).is_none() { progress::pending_skipped(); }
    #[cfg(not(xm1_display_storage))]
    apply_pending_in(engine, flag, &mut stock::PendingCommit::default());
}

#[inline(always)]
unsafe fn apply_pending_in(engine: Engine, flag: usize, state: &mut stock::PendingCommit) {
    let sampled = stock::sample_pending(engine, state);
    let options = commit::CommitOptions {
        alternate_masks: stock::byte(0x916610) != 0,
        reverse_vertical: stock::byte(0x916611) != 0,
    };
    stock::put_word(flag, 0);
    if sampled == commit::CommitPending(1) {
        progress::buffer_published();
        state.prepare_defaults(options.alternate_masks);
        publish::prepared_inputs(engine, state);
        state.prepare_saved_geometry(options.reverse_vertical);
        publish::prepared_saved(engine, &state.saved);
        commit::write_saved(engine, &mut state.saved, &mut Device::plain());
    }
}

#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_commit_zero()->i32{let _progress=progress::Scope::enter(progress::Entry::CommitZero);commit_engine(0)}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_commit_one()->i32{
    let _progress=progress::Scope::enter(progress::Entry::CommitOne);
    // The withhold-line56 control: every line-56 commit returns before applying or draining, for the whole boot.
    if cfg!(feature="defect_withhold_line56") { return 0; }
    let result=commit_engine(1);
    #[cfg(xm1_display_lamp)]
    lamp_step();
    result
}

/// One lamp step on the line-56 commit (engine One only): from `lamp::ARM_TICK` until Task 59's gate has passed
/// and Task 1 has started, shows `lamp::stall`'s code as dark pulses on a lit lamp. Pin 2 of 0xfff893c0 at 0
/// (`ASSERTED`) lights the lamp, at 1 (`RELEASED`) puts it out. The first store asserts, so an odd store count
/// leaves it asserted. A healthy latch (bit 31 of `display_progress::LAMP_CODE`) releases once if the code stored.
#[cfg(xm1_display_lamp)]
#[inline(never)]
unsafe fn lamp_step() {
    use crate::lamp;
    use xm1_trace_wire::display_progress::*;
    const LAMP: *mut u32 = 0xfff8_93c0 as *mut u32;
    const ASSERTED: u32 = 0x0004_0000;
    const RELEASED: u32 = 0x0004_0004;
    const HEALTHY: u32 = 0x8000_0000;
    let cell = |offset: u32| (ALIAS | (BASE + offset)) as *mut u32;
    let tick = read_volatile(0x400c_0800 as *const u32);
    let code = read_volatile(cell(LAMP_CODE));
    if tick < lamp::ARM_TICK || code & HEALTHY != 0 { return; }
    // Domain A's slot ids (0x400622d4) and task records (0x4005ff0c, 0x38 per slot, state byte at +0x0c).
    let task1_started = (1..=120u32).find(|slot| read_volatile((0x4006_22d4 + 4 * (slot - 1)) as *const u32) == 1)
        .is_some_and(|slot| read_volatile((0x4005_ff0c + 0x38 * (slot - 1) + 0x0c) as *const u8) != 0);
    let inputs = lamp::Inputs {
        machine2: read_volatile(0x0097_2e8c as *const u16), machine5: read_volatile(0x0097_2e92 as *const u16),
        gate_passed: read_volatile(0x0095_70ac as *const u32) == 0x3f, task1_started,
    };
    let stores = read_volatile(cell(LAMP_STORES));
    let Some(stall) = lamp::stall(inputs) else {
        write_volatile(cell(LAMP_CODE), code | HEALTHY);
        if stores != 0 { write_volatile(LAMP, RELEASED); write_volatile(cell(LAMP_STORES), stores + 1); }
        return;
    };
    let (first, last) = xm1_trace_wire::journal::STARTUP_WRITTEN_PHASES;
    let journal = if (first..=last).contains(&read_volatile(xm1_trace_wire::journal::STARTUP_RECEIPT_PHASE as *const u32)) {
        lamp::Journal::Generation2
    } else { lamp::Journal::NoGeneration };
    if code == 0 { write_volatile(cell(LAMP_START_TICK), tick); }
    write_volatile(cell(LAMP_CODE), lamp::code_word(stall, journal));
    let asserted = stores == 0 || !lamp::dark(stall, journal, tick.wrapping_sub(read_volatile(cell(LAMP_START_TICK))));
    if stores == 0 || asserted != (stores & 1 != 0) {
        write_volatile(LAMP, if asserted { ASSERTED } else { RELEASED });
        write_volatile(cell(LAMP_STORES), stores + 1);
    }
}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_capture(e:u32,packet:*const u32)->i32{
    let _progress=progress::Scope::enter(progress::Entry::Capture);
    let engine=match engine(e){Ok(engine)=>engine,Err(error)=>return error.stock()};let configuration=commit::CaptureConfiguration{mode:commit::CaptureMode(read_volatile(packet)),selector:commit::ConfigurationSelector(read_volatile(packet.add(1))),auxiliary:commit::ConfigurationAuxiliary(read_volatile(packet.add(2)))};
    let state=&mut EngineState::zero();
    state.runtime=stock::load_runtime(engine);let first=state.runtime.capture_count==0;
    let same=!first&&state.runtime.mode==configuration.mode&&state.runtime.selector==configuration.selector&&state.runtime.auxiliary==configuration.auxiliary;
    if first{publish::reset_runtime(engine,configuration);}
    let result=commit::capture(engine,state,configuration,&mut Device{immediate:None,force_clear:None,waiting:Some(engine)},&mut Registration);
    if !same{if !first{publish::runtime_configuration(engine,&state.runtime);}stock::put_byte(stock::runtime_base(engine)+0x54,state.runtime.capture_count);}result
}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_scheduler_register(packet:*mut u32,output:*mut u32)->i32{
    let _progress=progress::Scope::enter(progress::Entry::SchedulerRegister);
    let request=request(read_volatile(packet),read_volatile(packet.add(1)),read_volatile(packet.add(2)),read_volatile(packet.add(3)));let mut handle=scheduler::Handle(0);let mut observer=RegistrationOutput{packet,output};scheduler::Scheduler::new(StockScheduler).register_source_observed(request,&mut handle,selected_handler,&mut Device::plain(),&mut observer).map_or_else(|error|error.stock_code(),|()|0)
}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub extern "C" fn xm1_scanout_isr_zero(){let _progress=progress::Scope::enter(progress::Entry::IsrZero);scheduler::Scheduler::new(StockScheduler).dispatch(scheduler::Handler::TimingZero,&mut Device::plain(),&mut Invoke);}
#[cfg_attr(not(feature = "library"), no_mangle)]
pub extern "C" fn xm1_scanout_isr_one(){let _progress=progress::Scope::enter(progress::Entry::IsrOne);scheduler::Scheduler::new(StockScheduler).dispatch(scheduler::Handler::TimingOne,&mut Device::plain(),&mut Invoke);}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_reset(e:u32)->i32{match engine(e){Ok(engine)=>{timing::reset(engine,&mut Device::plain());0},Err(error)=>error.stock()}}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_wait(e:u32)->i32{match engine(e){Ok(engine)=>{timing::wait_input_ready(engine,&mut Device::plain());0},Err(error)=>error.stock()}}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_timing_flush(e:u32)->i32{let engine=match engine(e){Ok(engine)=>engine,Err(error)=>return error.stock()};let mut state=stock::load_timing(engine);if state.pending.0!=0{stock::put_word(stock::timing_base(engine)+0x10,0);}timing::flush(engine,&mut state,&mut Device{immediate:None,force_clear:Some(engine),waiting:None}) as i32}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_timing_defaults(e:u32,output:*mut u32)->i32{let engine=match engine(e){Ok(engine)=>engine,Err(error)=>return error.stock()};let mut value=read_volatile(output);timing::acquire_defaults(timing::DefaultSelection(stock::byte(stock::timing_base(engine)+0x1c)),&mut value,&mut CalibrationInput);write_volatile(output,value);0}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_timing_immediate(e:u32,packet:*const u8)->i32{let engine=match engine(e){Ok(engine)=>engine,Err(error)=>return error.stock()};let mut state=stock::load_timing(engine);let selection=timing::DefaultSelection(read_volatile(packet.add(4)));stock::put_byte(stock::timing_base(engine)+0x1c,selection.0);let packet=timing::ImmediatePacket{interval:u16::from_le_bytes([read_volatile(packet),read_volatile(packet.add(1))]),selector:read_volatile(packet.add(2)),flag:read_volatile(packet.add(3)),selection};timing::immediate(engine,&mut state,packet,&mut CalibrationInput,&mut Device{immediate:Some(engine),force_clear:None,waiting:None}) as i32}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_timing_stage(e:u32,packet:*mut u32)->i32{let engine=match engine(e){Ok(engine)=>engine,Err(error)=>return error.stock()};let(Some(mode),Some(route),Some(rate))=(timing::TimingMode::parse(read_volatile(packet)),timing::TimingRoute::parse(read_volatile(packet.add(1))),timing::TimingRate::parse(read_volatile(packet.add(2))))else{return -30;};let mut configuration=timing::TimingConfiguration{mode,route,rate};let mut states=[timing::TimingState::zero(),timing::TimingState::zero()];states[engine.index()]=stock::load_timing(engine);stock::put_word(stock::timing_base(Engine::Zero),engine.index() as u32);stock::put_word(stock::timing_base(Engine::One),engine.index() as u32);stock::put_word(stock::timing_base(engine)+0x10,0);stock::put_word(stock::timing_base(engine)+4,mode.raw());stock::put_word(stock::timing_base(engine)+8,route.raw());stock::put_word(stock::timing_base(engine)+12,rate.raw());if matches!(rate.raw(),0|3){write_volatile(packet.add(2),2);}timing::stage(engine,&mut states,&mut configuration,&mut CalibrationInput);stock::store_staged_timing(engine,&states[engine.index()]);0}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_formatter_flush(e:u32)->i32{let engine=match engine(e){Ok(engine)=>engine,Err(error)=>return error.stock()};let mut state=stock::load_formatter(engine);if state.pending.0!=0{stock::put_word(stock::formatter_base(engine)+0x34,0);}timing::formatter_flush(engine,&mut state,&mut Device::plain());0}
#[cfg_attr(not(feature = "fixed_bank"), no_mangle)]
pub unsafe extern "C" fn xm1_scanout_formatter_strobe(e:u32)->i32{match engine(e){Ok(engine)=>{timing::formatter_strobe(engine,&mut Device::plain());0},Err(error)=>error.stock()}}
