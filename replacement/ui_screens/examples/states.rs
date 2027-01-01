//! Fixed screens for the pictures and the tests.

use ui_screens::*;

const fn known<T: Copy>(value: Option<T>) -> T {
    match value {
        Some(value) => value,
        None => panic!("an example value is out of range"),
    }
}

/// Live view in P, ISO 400, Velvia and DR200, with `compensation` thirds of a stop.
pub fn live_view(compensation: i8) -> LiveView {
    LiveView {
        shooting: Shooting::Dial(Exposure::Program {
            shutter: ShutterSpeed::named("1/250"),
            aperture: Aperture::named("F4.5"),
            compensation: known(Stops::from_thirds(compensation)),
        }),
        gain: Gain::new(Sensitivity::Fixed(known(Iso::named("400"))), DynamicRange::Dr200)
            .unwrap_or_else(|_| panic!("ISO 400 allows DR200")),
        battery: Battery::Full,
        not_kept: None,
        shutter: ShutterRelease::Free,
        marks: LiveMarks::Values,
        guidelines: Guidelines::ThreeByThree,
        readiness: Readiness::Ready {
            frames: FramesLeft(412),
            film: FilmSimulation::Velvia,
            focus: Focus::Auto { area: FocusArea::CENTRE, state: FocusState::Idle },
        },
    }
}
