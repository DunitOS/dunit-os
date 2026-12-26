//! Kernel locks and one-time publication. IRQ-shared state uses
//! IrqSafeSpinLock; ordinary SpinLock users must exclude interrupt reentry.
//! Guards stay on the acquiring CPU and restore its prior interrupt state.

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
pub(crate) mod irq_off_probe;

/// Current CPU-local maskable IRQ state, independent of register encoding.
#[inline]
pub fn interrupts_enabled() -> bool {
    crate::arch::local_irq::enabled()
}

/// Mask normal IRQ delivery on the current CPU.
#[inline]
pub fn disable_interrupts() {
    unsafe { crate::arch::local_irq::disable() }
}

/// Unmask normal IRQ delivery at an established IRQ-safe boundary.
#[inline]
pub fn enable_interrupts() {
    unsafe { crate::arch::local_irq::enable() }
}

/// RAII-страж, запрещающий прерывания на время своей жизни и восстанавливающий
/// предыдущее состояние IRQ при уничтожении. Безопасен при вложенности: каждый
/// страж запоминает своё исходное состояние, поэтому внутренний страж никогда
/// не включит прерывания раньше внешнего.
pub struct InterruptGuard {
    were_enabled: bool,
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    started_ns: Option<u64>,
    // IRQ mask belongs to the acquiring CPU; this guard must never migrate.
    _cpu_bound: PhantomData<*mut ()>,
}

impl InterruptGuard {
    #[inline]
    pub fn new() -> Self {
        let were_enabled = interrupts_enabled();
        disable_interrupts();
        Self {
            were_enabled,
            #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
            started_ns: if were_enabled {
                irq_off_probe::start_guard()
            } else {
                None
            },
            _cpu_bound: PhantomData,
        }
    }
}

impl Default for InterruptGuard {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for InterruptGuard {
    #[inline]
    fn drop(&mut self) {
        if self.were_enabled {
            #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
            if let Some(started_ns) = self.started_ns {
                irq_off_probe::finish_guard(started_ns);
            }
            enable_interrupts();
        }
    }
}

/// Простой test-and-set spinlock для данных, разделяемых только кооперативными
/// путями ядра (не из контекста прерывания).
pub struct SpinLock<T: ?Sized> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// Лок обеспечивает эксклюзивный доступ, поэтому его можно безопасно делить между
// потоками/ядрами, если сами данные допускают передачу между ними.
unsafe impl<T: Send + ?Sized> Sync for SpinLock<T> {}
unsafe impl<T: Send + ?Sized> Send for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }
}

impl<T: ?Sized> SpinLock<T> {
    /// Захватывает лок, крутясь до освобождения.
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            self.wait_until_unlocked();
        }
        SpinLockGuard {
            lock: self,
            _cpu_bound: PhantomData,
        }
    }

    fn wait_until_unlocked(&self) {
        while self.locked.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
    }

    /// Пытается захватить лок без ожидания. Возвращает `None`, если он занят.
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        if self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(SpinLockGuard {
                lock: self,
                _cpu_bound: PhantomData,
            })
        } else {
            None
        }
    }

    /// One actual weak-CAS attempt for the private bounded shared child
    /// PMM probe. Unlike lock(), this never waits or spins internally.
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    #[inline(always)]
    pub(crate) fn try_lock_weak(&self) -> Option<SpinLockGuard<'_, T>> {
        self.locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| SpinLockGuard {
                lock: self,
                _cpu_bound: PhantomData,
            })
    }

    #[inline(always)]
    fn release(&self) {
        self.locked.store(false, Ordering::Release);
    }
}

pub struct SpinLockGuard<'a, T: ?Sized> {
    lock: &'a SpinLock<T>,
    _cpu_bound: PhantomData<*mut ()>,
}

// A shared guard exposes &T, so sharing requires T: Sync even when the
// protected value is merely Send. The guard itself cannot migrate.
unsafe impl<T: Sync + ?Sized> Sync for SpinLockGuard<'_, T> {}

impl<T: ?Sized> Deref for SpinLockGuard<'_, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> DerefMut for SpinLockGuard<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: ?Sized> Drop for SpinLockGuard<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        self.lock.release();
    }
}

/// Spinlock, который дополнительно запрещает прерывания на время удержания.
///
/// Нужен для данных, к которым обращается и кооперативный путь ядра, и
/// обработчик прерывания (например, таблица процессов и путь преемпшна из IRQ
/// таймера). Прерывания запрещаются ДО захвата лока и восстанавливаются ПОСЛЕ
/// его освобождения, поэтому на одном ядре обработчик прерывания физически не
/// может вклиниться в критическую секцию. Ожидание чужого владельца сохраняет
/// исходное разрешение прерываний, если вызывающий код не держит внешний страж.
pub struct IrqSafeSpinLock<T: ?Sized> {
    inner: SpinLock<T>,
}

unsafe impl<T: Send + ?Sized> Sync for IrqSafeSpinLock<T> {}
unsafe impl<T: Send + ?Sized> Send for IrqSafeSpinLock<T> {}

impl<T> IrqSafeSpinLock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            inner: SpinLock::new(data),
        }
    }
}

impl<T: ?Sized> IrqSafeSpinLock<T> {
    /// Запрещает прерывания и захватывает лок.
    pub fn lock(&self) -> IrqSafeSpinLockGuard<'_, T> {
        loop {
            let irq = InterruptGuard::new();
            if !irq.were_enabled {
                let guard = self.inner.lock();
                return IrqSafeSpinLockGuard { guard, _irq: irq };
            }
            if let Some(guard) = self.inner.try_lock() {
                return IrqSafeSpinLockGuard { guard, _irq: irq };
            }
            drop(irq);
            self.inner.wait_until_unlocked();
        }
    }

    /// Пытается захватить лок без ожидания, предварительно запретив прерывания.
    /// Если лок занят, прерывания восстанавливаются и возвращается `None`.
    pub fn try_lock(&self) -> Option<IrqSafeSpinLockGuard<'_, T>> {
        let irq = InterruptGuard::new();
        match self.inner.try_lock() {
            Some(guard) => Some(IrqSafeSpinLockGuard { guard, _irq: irq }),
            None => None,
        }
    }
}

/// Порядок полей важен: `Drop` для структуры сначала освобождает лок (`guard`),
/// и лишь затем уничтожается `_irq`, восстанавливая IF. Так прерывания снова
/// включаются только после того, как лок отпущен.
pub struct IrqSafeSpinLockGuard<'a, T: ?Sized> {
    guard: SpinLockGuard<'a, T>,
    _irq: InterruptGuard,
}

impl<T: ?Sized> Deref for IrqSafeSpinLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T: ?Sized> DerefMut for IrqSafeSpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

/// Write-once cell for `static` singletons that are initialised exactly once
/// during early boot and then only read. Replaces the `static mut ... : Option<T>`
/// + `unsafe { X = Some(..) }` / `unsafe { X.as_ref() }` pattern: `set` succeeds
/// only for the first caller (serialised by an atomic), and `get` hands out a
/// shared `&T` without `unsafe` at the call site. The stored `T` must provide its
/// own interior synchronisation (e.g. atomics or a `SpinLock`) if it is mutated
/// after publication — `OnceCell` guarantees single initialisation, not interior
/// mutability.
pub struct OnceCell<T> {
    initialized: AtomicBool,
    // `true` only while `set` is writing; readers spin until it clears so a
    // concurrent `get` never observes a half-written value.
    writing: AtomicBool,
    value: UnsafeCell<Option<T>>,
}

unsafe impl<T: Send + Sync> Sync for OnceCell<T> {}
unsafe impl<T: Send> Send for OnceCell<T> {}

impl<T> OnceCell<T> {
    pub const fn new() -> Self {
        Self {
            initialized: AtomicBool::new(false),
            writing: AtomicBool::new(false),
            value: UnsafeCell::new(None),
        }
    }

    /// Initialise the cell. Returns `Ok(())` for the first caller and
    /// `Err(value)` (handing the value back) if it was already initialised or a
    /// concurrent `set` won the race.
    pub fn set(&self, value: T) -> Result<(), T> {
        if self
            .writing
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(value);
        }
        if self.initialized.load(Ordering::Acquire) {
            self.writing.store(false, Ordering::Release);
            return Err(value);
        }
        unsafe {
            *self.value.get() = Some(value);
        }
        self.initialized.store(true, Ordering::Release);
        self.writing.store(false, Ordering::Release);
        Ok(())
    }

    /// Shared reference to the value, or `None` before initialisation.
    pub fn get(&self) -> Option<&T> {
        if !self.initialized.load(Ordering::Acquire) {
            return None;
        }
        // A `set` may still be clearing its flag; the store to `value` is already
        // visible (initialized was released after it), so the reference is sound.
        unsafe { (*self.value.get()).as_ref() }
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized.load(Ordering::Acquire)
    }
}

impl<T> Default for OnceCell<T> {
    fn default() -> Self {
        Self::new()
    }
}
