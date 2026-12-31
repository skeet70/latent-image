//! What the load does where stock waits for good or writes past the settings bank. The comparison with stock covers the rest.
use crate::profile::{BankPage, CameraVersion, Description, Directory, Event, Identified, Loader, Loading, Message, Origin, PageNumber, Request, Services, Status, Ticks};
use crate::shared::{zeroed, Callback};

const CALLER: Callback = Callback(0x1234);
/// The settings bank ends here for a profile.
const BANK_END: u32 = 0x42_0000;

struct Camera { loading: &'static Loading, identified: Identified, pauses: bool, pages: u16, waited: u32, kept: Vec<u32>, prepared: Vec<Origin>, defaults: usize, polling: bool, told: Vec<(u32, u32)> }
impl Services for Camera {
    fn attached(&mut self) -> bool { true }
    fn description(&mut self, to: &mut Description) -> Identified { to.fill(7); self.identified }
    fn camera_version(&self) -> CameraVersion { CameraVersion([0; 2]) }
    fn delay(&mut self, ticks: Ticks) { self.waited += ticks.0; assert!(self.waited < 60_000, "waits for good"); }
    fn forget_events(&mut self) {}
    fn wait(&mut self, event: Event, ticks: Ticks) -> bool {
        self.waited += ticks.0;
        event != Event::Paused || self.pauses
    }
    fn pause_polling(&mut self) { self.polling = false; }
    fn resume_polling(&mut self) { self.polling = true; }
    fn ask_page_count(&mut self) { self.loading.pages.set(self.pages); }
    fn ask_page(&mut self, page: PageNumber) { self.loading.delivered.set(PageNumber(if page == PageNumber::LAST { self.pages.wrapping_sub(1) } else { page.0.wrapping_sub(1) })); }
    fn signed(&self, _: u32) -> bool { true }
    fn keep_page(&mut self, page: BankPage, _: u32) { self.kept.push(page.0); }
    fn stored_profile(&mut self, _: usize) -> bool { true }
    fn default_profile(&mut self) { self.defaults += 1; }
    fn unreadable(&mut self) {}
    fn prepare(&mut self, origin: Origin) { self.prepared.push(origin); }
    fn use_tables(&mut self) {}
    fn call(&mut self, callback: Callback, status: Status) { self.told.push((callback.0, status.0)); }
}

fn asked(request: Request, purpose: u32, change: impl FnOnce(&mut Camera)) -> Camera {
    let loading = zeroed::<Loading>();
    loading.message.set(Message { request, sender: 0, receiver: 0, bytes: 8, payload: 0 });
    loading.caller.set(CALLER);
    loading.purpose.set(purpose);
    let mut camera = Camera { loading, identified: Identified::Yes, pauses: true, pages: 8, waited: 0, kept: Vec::new(), prepared: Vec::new(), defaults: 0, polling: true, told: Vec::new() };
    change(&mut camera);
    Loader { loading, directory: zeroed::<Directory>(), services: &mut camera }.handle_message();
    camera
}

#[test]
fn a_page_count_outside_the_bank_ends_in_the_default() {
    for pages in [0, 3, 129, 0xffff] {
        let camera = asked(Request::LOAD, 0, |camera| camera.pages = pages);
        assert_eq!((camera.kept.len(), camera.defaults, camera.prepared.as_slice()), (0, 1, [Origin::Stored].as_slice()), "{pages} pages");
    }
}
#[test]
fn the_largest_profile_fills_the_bank_and_no_more() {
    let camera = asked(Request::LOAD, 0, |camera| camera.pages = 128);
    let mut kept = camera.kept.clone();
    kept.sort_unstable();
    assert_eq!(kept, (0x3e_0000..BANK_END).step_by(0x800).collect::<Vec<_>>());
    assert_eq!(camera.prepared, [Origin::Lens]);
}
#[test]
fn a_lens_that_never_says_what_it_is_ends_in_the_default() {
    let camera = asked(Request::LOAD, 0, |camera| camera.identified = Identified::UnderWay);
    assert_eq!((camera.defaults, camera.told.as_slice()), (1, [(CALLER.0, 0)].as_slice()));
}
#[test]
fn a_watch_that_does_not_pause_ends_in_the_default_and_polls_on() {
    let camera = asked(Request::LOAD, 0, |camera| camera.pauses = false);
    assert_eq!((camera.defaults, camera.polling, camera.kept.len()), (1, true, 0));
}
#[test]
fn requests_of_the_lens_service_are_answered_without_a_load() {
    for (request, purpose, status) in [(Request::LOAD, 6, Status::REFUSED), (Request::STORE, 0, Status::DONE), (Request(0x7404), 0, Status::REFUSED)] {
        let camera = asked(request, purpose, |_| {});
        assert_eq!((camera.told.as_slice(), camera.prepared.len()), ([(CALLER.0, status.0)].as_slice(), 0), "{request:?}");
    }
}
