#pragma once

#include <xkbcommon/xkbcommon.h>

#include <cstdint>
#include <string>

// One key on a US keyboard. `code` is a Linux evdev code (KEY_A is 30,
// KEY_BACKSPACE is 14). `shift` means the symbol is the shifted one, so
// "A" is Shift+A and "!" is Shift+1.
struct EvdevKey {
    uint32_t code = 0;
    bool shift = false;
    explicit operator bool() const { return code != 0; }
};

// The physical US layout. KeyboardPOP used to number keysyms from evdev 1,
// which put BackSpace on evdev 2. That code is KEY_1, so apps that type the
// physical key (Brave does) inserted "1" instead of deleting.
class UsKeymap {
public:
    UsKeymap();

    bool ok() const { return m_ok; }
    // The evdev code for a keysym already on the layout, or nothing.
    EvdevKey key(xkb_keysym_t keysym) const;
    // A symbol the US layout has no key for (an emoji, "€") gets its own
    // key past F12, so it never lands on BackSpace, Enter, or a letter.
    // True when the keymap text changed and must be uploaded again.
    bool ensure(xkb_keysym_t keysym);
    std::string keymapText() const;

private:
    struct Level {
        xkb_keysym_t base = XKB_KEY_NoSymbol;
        xkb_keysym_t shifted = XKB_KEY_NoSymbol;
        bool present = false;
    };
    struct Binding {
        uint16_t evdev = 0;
        bool shift = false;
    };

    void remember(xkb_keysym_t keysym, uint16_t evdev, bool shift);
    void forget(xkb_keysym_t keysym);
    const Binding *find(xkb_keysym_t keysym) const;

    // Indexed by evdev code. 247 + 8 is XKB keycode 255, the top of the map.
    Level m_level[248]{};
    // Keysym to the key that types it.
    static constexpr int MapSlots = 1024;
    xkb_keysym_t m_syms[MapSlots]{};
    Binding m_bindings[MapSlots]{};
    int m_count = 0;
    // Evdev codes the US layout leaves blank. Extra symbols reuse these, and
    // once they're full the oldest one is reused so a new symbol can't land
    // on BackSpace or a letter.
    static constexpr int SpareMax = 32;
    uint16_t m_spares[SpareMax]{};
    xkb_keysym_t m_spareSym[SpareMax]{};
    int m_spareCount = 0;
    int m_spareNext = 0;
    bool m_ok = false;
};
