// The desktop tests expect Windows and Linux shortcuts. Bun reports the platform of the computer that
// runs them, so without this they fail on a Mac. Tests about Mac shortcuts name the platform themselves.
Object.defineProperty(globalThis.navigator, "platform", { value: "Win32", configurable: true });
