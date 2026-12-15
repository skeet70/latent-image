use crate::record::{Field, MODE_MASK, PRIMARY, QUERY_STACK, ROOT_A, Refusal, STACK_BASE, STACK_BYTES, SVC_ARM_IRQ_ENABLED_FIQ_MASKED, Sample, TaskResult};
use crate::transition::QueryContext;
use xm1_rtos_own_first::{Domain, GuestAddress, Task, layout::{DomainId, TaskSlot}, task_id};

const ROOTS: GuestAddress = GuestAddress(0x0096_bd20);
const ROOT_B: GuestAddress = GuestAddress(0x400d_daa0);
const TICK_WORD: GuestAddress = GuestAddress(0x400c_0800);
const STOCK_A_CORE: u32 = 0x0004_12bc;
const STOCK_A_QUERY: u32 = 0x0004_118c;
const STOCK_B_QUERY: u32 = 0x000d_118c;
const ADMITTED_SLOT: u32 = 1;

pub trait Cpu {
    fn status(&self) -> u32;
    fn core(&self) -> u32;
    fn stack_pointer(&self) -> u32;
    fn load(&self, address: GuestAddress) -> u32;
    fn current_task_query(&mut self) -> TaskResult;
}

pub struct Context<C>(pub C);

impl<C: Cpu> Context<C> {
    fn stock_roots(&self, root: u32) -> bool {
        root == ROOT_A && self.0.load(ROOTS.offset(4)) == ROOT_B.0
            && self.0.load(GuestAddress(ROOT_A).offset(0x1618)) == STOCK_A_CORE
            && self.0.load(GuestAddress(ROOT_A).offset(0x16c)) == STOCK_A_QUERY
            && self.0.load(ROOT_B.offset(0x16c)) == STOCK_B_QUERY
    }
}

impl<C: Cpu> QueryContext for Context<C> {
    #[cfg(test)]
    fn eligible_writer(&mut self) -> bool {
        self.0.status() & MODE_MASK == SVC_ARM_IRQ_ENABLED_FIQ_MASKED && self.0.core() == PRIMARY
            && self.0.load(Domain::A.words().handler_context) == 0
    }

    fn capture(&mut self, sample: &mut Sample) -> Result<(), Refusal> {
        let cpu = &self.0;
        let status = cpu.status();
        sample.insert(Field::Cpsr, status);
        if status & MODE_MASK != SVC_ARM_IRQ_ENABLED_FIQ_MASKED { return Err(Refusal::Mode); }
        let core = cpu.core();
        sample.insert(Field::Core, core);
        if core != PRIMARY { return Err(Refusal::Mode); }
        let root = cpu.load(ROOTS);
        sample.insert(Field::Root, root);
        if !self.stock_roots(root) { return Err(Refusal::Root); }
        let domain = Domain::A.words();
        let context = cpu.load(domain.handler_context);
        sample.insert(Field::Context, context);
        if context != 0 { return Err(Refusal::Context); }
        let node = Task(GuestAddress(cpu.load(domain.running)));
        sample.insert(Field::Node, node.0.0);
        let Some(slot) = TaskSlot::new(ADMITTED_SLOT) else { return Err(Refusal::Node); };
        if node != domain.task(slot) { return Err(Refusal::Node); }
        let tag = cpu.load(node.domain());
        sample.insert(Field::Domain, tag);
        if tag != DomainId::A.word() { return Err(Refusal::Domain); }
        let descriptor = domain.task_definition(slot);
        let backlink = cpu.load(node.definition());
        sample.insert(Field::Backlink, backlink);
        if backlink != descriptor.0.0 { return Err(Refusal::Descriptor); }
        let descriptor_slot = cpu.load(descriptor.slot());
        let exists = cpu.load(descriptor.exists());
        sample.insert(Field::Slot, descriptor_slot);
        sample.insert(Field::Exists, exists);
        if descriptor_slot != slot.get() || exists != 1 { return Err(Refusal::Descriptor); }
        let stack = cpu.load(descriptor.stack());
        let bytes = cpu.load(descriptor.stack_size());
        let sp = cpu.stack_pointer();
        sample.insert(Field::Stack, stack);
        sample.insert(Field::StackBytes, bytes);
        sample.insert(Field::Sp, sp);
        if stack != STACK_BASE || bytes != STACK_BYTES || sp & 7 != 0 || GuestAddress(sp).physical() != sp
            || !sp.checked_sub(QUERY_STACK).is_some_and(|bottom| bottom >= stack)
            || sp > stack + bytes {
            return Err(Refusal::Stack);
        }
        sample.insert(Field::Tick, cpu.load(TICK_WORD));
        if cpu.load(domain.running) != node.0.0 || cpu.load(domain.handler_context) != context || !self.stock_roots(cpu.load(ROOTS)) {
            return Err(Refusal::Changed);
        }
        sample.mark_coherent();
        Ok(())
    }

    #[inline(never)]
    fn predict(&self, node: u32) -> TaskResult {
        TaskResult(task_id(Domain::A.words().task_table, GuestAddress(node)).0)
    }

    fn query(&mut self) -> TaskResult {
        self.0.current_task_query()
    }

    fn tick(&self) -> u32 {
        self.0.load(TICK_WORD)
    }
}
