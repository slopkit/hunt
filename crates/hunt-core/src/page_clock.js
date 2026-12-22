// Moves the wall clock a page sees. Hunt runs this in every document (before
// its own scripts) and again in running ones when the Clock Shift changes.
// `state` is { offsetMs, frozenMs }: frozenMs wins, and both empty is real time.
// Like Jetlag it moves the wall clock only: timers and performance.now() run on.
((state) => {
  const key = Symbol.for("@slopkit/hunt/page-clock");
  const installed = globalThis[key];
  if (installed) {
    installed.state = state;
    return;
  }
  const RealDate = globalThis.Date;
  const clock = { state };
  Object.defineProperty(globalThis, key, { value: clock });
  const now = () => clock.state.frozenMs ?? RealDate.now() + clock.state.offsetMs;

  const ShiftedDate = function Date(...args) {
    if (!new.target) return new RealDate(now()).toString();
    return Reflect.construct(RealDate, args.length ? args : [now()], new.target);
  };
  Object.defineProperty(ShiftedDate, "length", { value: 7 });
  for (const name of ["parse", "UTC"]) {
    Object.defineProperty(ShiftedDate, name, Object.getOwnPropertyDescriptor(RealDate, name));
  }
  Object.defineProperty(ShiftedDate, "now", {
    value: { now: () => now() }.now,
    writable: true,
    configurable: true,
  });
  // One prototype, so dates made before and after are `instanceof` both.
  Object.defineProperty(ShiftedDate, "prototype", { value: RealDate.prototype, writable: false });
  Object.defineProperty(RealDate.prototype, "constructor", {
    value: ShiftedDate,
    writable: true,
    configurable: true,
  });
  Object.defineProperty(globalThis, "Date", {
    value: ShiftedDate,
    writable: true,
    configurable: true,
  });

  // Intl formats "now" when it gets no date.
  const format = Intl.DateTimeFormat.prototype;
  const getter = Object.getOwnPropertyDescriptor(format, "format");
  const bound = new WeakMap();
  Object.defineProperty(format, "format", {
    ...getter,
    get() {
      const real = getter.get.call(this);
      if (!bound.has(real)) bound.set(real, (date) => real(date === undefined ? now() : date));
      return bound.get(real);
    },
  });
  const toParts = format.formatToParts;
  format.formatToParts = function formatToParts(date) {
    return toParts.call(this, date === undefined ? now() : date);
  };
})(HUNT_CLOCK_STATE);
