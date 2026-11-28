//! What a caller keeps: the public `*_in` constructors build a setup on the
//! native platform, and `NATIVE` serves as a `&'static dyn Platform`.
use up_rust::transport::error::SetupRefused;
use up_rust::two_mode::{
    BindingSetup, HandoffRuntime, LendingRuntime, Platform, StartupError, StartupMemory,
    TransportSetup,
};
use up_rust_core::platform::NATIVE;

fn lending<S>(memory: &StartupMemory, binding: S) -> Result<TransportSetup, StartupError>
where
    S: BindingSetup,
    S::Running: LendingRuntime,
{
    TransportSetup::lending_in(memory, binding)
}

fn try_lending<S>(memory: &StartupMemory, binding: S) -> Result<TransportSetup, SetupRefused<S>>
where
    S: BindingSetup,
    S::Running: LendingRuntime,
{
    TransportSetup::try_lending_in(memory, binding)
}

fn handoff<S>(memory: &StartupMemory, binding: S) -> Result<TransportSetup, StartupError>
where
    S: BindingSetup,
    S::Running: HandoffRuntime,
{
    TransportSetup::handoff_in(memory, binding)
}

fn try_handoff<S>(memory: &StartupMemory, binding: S) -> Result<TransportSetup, SetupRefused<S>>
where
    S: BindingSetup,
    S::Running: HandoffRuntime,
{
    TransportSetup::try_handoff_in(memory, binding)
}

fn main() {
    let runtime: &'static dyn Platform = &NATIVE;
    let _ = runtime.now();
}
