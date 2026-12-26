#include "evdevkeys.h"

#include <cstdio>
#include <string>

namespace {

std::string keysymName(xkb_keysym_t keysym) {
    char name[64];
    if (xkb_keysym_get_name(keysym, name, sizeof name) > 0)
        return name;
    const uint32_t codepoint = xkb_keysym_to_utf32(keysym);
    std::snprintf(name, sizeof name, codepoint <= 0xffff ? "U%04X" : "U%08X", codepoint);
    return name;
}

} // namespace

void UsKeymap::remember(xkb_keysym_t keysym, uint16_t evdev, bool shift) {
    if (keysym == XKB_KEY_NoSymbol || find(keysym) || m_count >= MapSlots)
        return;
    m_syms[m_count] = keysym;
    m_bindings[m_count] = Binding{evdev, shift};
    ++m_count;
}

void UsKeymap::forget(xkb_keysym_t keysym) {
    for (int i = 0; i < m_count; ++i)
        if (m_syms[i] == keysym)
            m_syms[i] = XKB_KEY_NoSymbol;
}

const UsKeymap::Binding *UsKeymap::find(xkb_keysym_t keysym) const {
    for (int i = 0; i < m_count; ++i)
        if (m_syms[i] == keysym)
            return &m_bindings[i];
    return nullptr;
}

UsKeymap::UsKeymap() {
    xkb_context *context = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    if (!context)
        return;
    xkb_rule_names names{};
    names.rules = "evdev";
    names.model = "pc105";
    names.layout = "us";
    xkb_keymap *map = xkb_keymap_new_from_names(context, &names, XKB_KEYMAP_COMPILE_NO_FLAGS);
    if (!map) {
        xkb_context_unref(context);
        return;
    }

    const xkb_keycode_t first = xkb_keymap_min_keycode(map);
    const xkb_keycode_t last = xkb_keymap_max_keycode(map);
    for (xkb_keycode_t keycode = first; keycode <= last; ++keycode) {
        if (keycode < 8)
            continue;
        const auto evdev = uint16_t(keycode - 8);
        if (evdev >= 248)
            continue;
        const xkb_keysym_t *level0 = nullptr;
        const xkb_keysym_t *level1 = nullptr;
        const int n0 = xkb_keymap_key_get_syms_by_level(map, keycode, 0, 0, &level0);
        const int n1 = xkb_keymap_key_get_syms_by_level(map, keycode, 0, 1, &level1);
        const xkb_keysym_t base = n0 > 0 ? level0[0] : XKB_KEY_NoSymbol;
        const xkb_keysym_t shifted = n1 > 0 ? level1[0] : XKB_KEY_NoSymbol;
        if (base == XKB_KEY_NoSymbol && shifted == XKB_KEY_NoSymbol)
            continue;
        // The lower evdev code wins, so the number row beats the keypad.
        m_level[evdev].present = true;
        m_level[evdev].base = base != XKB_KEY_NoSymbol ? base : shifted;
        m_level[evdev].shifted = shifted;
        if (base != XKB_KEY_NoSymbol)
            remember(base, evdev, false);
        if (shifted != XKB_KEY_NoSymbol && shifted != base)
            remember(shifted, evdev, true);
    }
    xkb_keymap_unref(map);
    xkb_context_unref(context);

    // KEY_DELETEFILE and KEY_CLOSECD are blank on the US map, and a client
    // that ignores the keymap could still act on them.
    auto dangerous = [](uint16_t evdev) { return evdev == 146 || evdev == 160; };
    for (uint16_t evdev = 1; evdev < 248 && m_spareCount < SpareMax; ++evdev) {
        if (m_level[evdev].present || dangerous(evdev))
            continue;
        m_spares[m_spareCount++] = evdev;
    }

    const EvdevKey backspace = key(XKB_KEY_BackSpace);
    const EvdevKey letter = key(XKB_KEY_a);
    m_ok = backspace.code == 14 && !backspace.shift && letter.code == 30 && !letter.shift && m_spareCount > 0;
}

EvdevKey UsKeymap::key(xkb_keysym_t keysym) const {
    const Binding *binding = find(keysym);
    if (!binding)
        return {};
    return EvdevKey{binding->evdev, binding->shift};
}

bool UsKeymap::ensure(xkb_keysym_t keysym) {
    if (keysym == XKB_KEY_NoSymbol || find(keysym) || m_spareCount == 0)
        return false;
    const int slot = m_spareNext % m_spareCount;
    ++m_spareNext;
    const uint16_t evdev = m_spares[slot];
    const xkb_keysym_t previous = m_spareSym[slot];
    if (previous != XKB_KEY_NoSymbol)
        forget(previous);
    m_level[evdev].present = true;
    m_level[evdev].base = keysym;
    m_level[evdev].shifted = XKB_KEY_NoSymbol;
    m_spareSym[slot] = keysym;
    remember(keysym, evdev, false);
    return true;
}

std::string UsKeymap::keymapText() const {
    std::string keycodes;
    std::string symbols;
    for (int evdev = 1; evdev < 248; ++evdev) {
        if (!m_level[evdev].present || m_level[evdev].base == XKB_KEY_NoSymbol)
            continue;
        const int xkbCode = evdev + 8;
        keycodes += "    <K" + std::to_string(evdev) + "> = " + std::to_string(xkbCode) + ";\n";
        symbols += "    key <K" + std::to_string(evdev) + "> { [ " + keysymName(m_level[evdev].base);
        if (m_level[evdev].shifted != XKB_KEY_NoSymbol && m_level[evdev].shifted != m_level[evdev].base)
            symbols += ", " + keysymName(m_level[evdev].shifted);
        symbols += " ] };\n";
    }
    auto modifier = [&](const char *name, xkb_keysym_t keysym) {
        const EvdevKey found = key(keysym);
        if (!found || found.shift)
            return std::string();
        return std::string("    modifier_map ") + name + " { <K" + std::to_string(found.code) + "> };\n";
    };
    symbols += modifier("Shift", XKB_KEY_Shift_L);
    symbols += modifier("Lock", XKB_KEY_Caps_Lock);
    symbols += modifier("Control", XKB_KEY_Control_L);
    symbols += modifier("Mod1", XKB_KEY_Alt_L);
    symbols += modifier("Mod4", XKB_KEY_Super_L);

    return "xkb_keymap {\n"
           "  xkb_keycodes \"keyboardpop\" {\n"
           "    minimum = 8;\n"
           "    maximum = 255;\n" +
           keycodes +
           "  };\n"
           "  xkb_types \"keyboardpop\" { include \"complete\" };\n"
           "  xkb_compatibility \"keyboardpop\" { include \"complete\" };\n"
           "  xkb_symbols \"keyboardpop\" {\n" +
           symbols +
           "  };\n"
           "};\n";
}
