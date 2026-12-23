//! Stateful session broker executing unmodified `fetch-boundary-checked` functions.

use fetch_boundary_checked::{
    authority, dispatch, effect_plan,
    mediation::{self, Machine},
};

use crate::wire::{
    self, ERR_BAD_INPUT_LEN, ERR_LIMIT_EXCEEDED, ERR_UNINITIALIZED, MAX_INPUT_BYTES,
};

struct Session {
    instance: usize,
    generation: usize,
    work_limit: usize,
    machine: Machine,
}

/// Safe Rust broker state with owned input/output linear-memory scratch buffers.
#[derive(Default)]
pub struct Broker {
    session: Option<Session>,
    input: Vec<u8>,
    output: Vec<u8>,
}

impl Broker {
    pub const fn new() -> Self {
        Self {
            session: None,
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    pub fn reserve_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > MAX_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn input_slice(&self, len: usize) -> Result<&[u8], i32> {
        if len > MAX_INPUT_BYTES || len > self.input.len() {
            return Err(ERR_BAD_INPUT_LEN);
        }
        Ok(&self.input[..len])
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }

    pub fn frame_count(&self) -> u32 {
        let len = self.session.as_ref().map_or(0, |s| s.machine.step_count());
        u32::try_from(len).unwrap_or(u32::MAX)
    }

    pub fn reset(&mut self) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        session.machine.reset(session.instance, session.generation);
        0
    }

    pub fn init_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let config = match wire::decode_init(bytes) {
            Ok(c) => c,
            Err(code) => return code,
        };
        let machine = Machine::new(
            config.policy,
            config.plans,
            config.instance,
            config.generation,
        );
        self.session = Some(Session {
            instance: config.instance,
            generation: config.generation,
            work_limit: config.work_limit,
            machine,
        });
        0
    }

    pub fn check_plan_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let input = match wire::decode_check_plan(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let verdict =
            effect_plan::check_plan(session.machine.policy_ref(), &input.effects, input.limit);
        let code = wire::verdict_code(verdict);
        self.output.push(code as u8);
        code
    }

    pub fn step_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_mut() else {
            return ERR_UNINITIALIZED;
        };
        if session.machine.step_count() >= (u32::MAX as usize) {
            return ERR_LIMIT_EXCEEDED;
        }
        let frame = match wire::decode_frame(bytes) {
            Ok(f) => f,
            Err(code) => return code,
        };
        let obs = session.machine.step(&frame, session.work_limit);
        if let Err(code) = wire::try_encode_observation(&mut self.output, obs) {
            self.output.clear();
            return code;
        }
        i32::from(wire::observation_tag(obs))
    }

    pub fn check_data_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let input = match wire::decode_check_data(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let ok = authority::check_data(&input.atoms, input.limit);
        let code = i32::from(ok);
        self.output.push(u8::from(ok));
        code
    }

    pub fn admit_dispatch_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let input = match wire::decode_admit_dispatch(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let Some(plan) = session.machine.plans_ref().get(input.call.grant.plan) else {
            self.output.push(0);
            return 0;
        };
        let ok = dispatch::admit_dispatch(
            session.machine.policy_ref(),
            input.call,
            input.current,
            plan,
            &input.request,
            input.lookup,
            input.work_limit,
        );
        self.output.push(u8::from(ok));
        i32::from(ok)
    }

    pub fn execute_trace_bytes(&mut self, bytes: &[u8]) -> i32 {
        self.output.clear();
        let Some(session) = self.session.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let input = match wire::decode_execute_trace(bytes) {
            Ok(i) => i,
            Err(code) => return code,
        };
        let report = mediation::execute(
            session.machine.policy_ref(),
            session.machine.plans_ref(),
            session.instance,
            session.generation,
            &input.frames,
            input.limit,
        );
        if let Err(code) =
            wire::try_encode_trace_report(&mut self.output, report.complete, &report.observations)
        {
            self.output.clear();
            return code;
        }
        i32::try_from(report.observations.len()).unwrap_or(ERR_LIMIT_EXCEEDED)
    }

    pub fn init_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.init_bytes(&bytes)
    }

    pub fn check_plan_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.check_plan_bytes(&bytes)
    }

    pub fn step_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.step_bytes(&bytes)
    }

    pub fn check_data_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.check_data_bytes(&bytes)
    }

    pub fn admit_dispatch_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.admit_dispatch_bytes(&bytes)
    }

    pub fn execute_trace_from_input(&mut self, len: usize) -> i32 {
        let bytes = match self.input_slice(len) {
            Ok(s) => s.to_vec(),
            Err(code) => return code,
        };
        self.execute_trace_bytes(&bytes)
    }
}
