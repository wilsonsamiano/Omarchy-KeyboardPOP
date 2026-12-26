// Every on-screen key must be the evdev code a US keyboard uses for it.
// BackSpace used to be evdev 2, which is the physical "1" key.
#include "../src/evdevkeys.h"

#include <cstdio>
#include <cstdlib>
#include <string>
#include <xkbcommon/xkbcommon.h>

namespace {

int g_failed = 0;

void expect(bool ok, const char *message) {
    if (ok)
        return;
    std::fprintf(stderr, "FAIL %s\n", message);
    ++g_failed;
}

void expectKey(const UsKeymap &map, xkb_keysym_t keysym, uint32_t code, bool shift, const char *name) {
    const EvdevKey key = map.key(keysym);
    if (key.code == code && key.shift == shift)
        return;
    std::fprintf(stderr, "FAIL %s: evdev %u shift %d, wanted %u shift %d\n", name, key.code, key.shift, code, shift);
    ++g_failed;
}

} // namespace

int main() {
    UsKeymap map;
    expect(map.ok(), "US keymap loaded with BackSpace on 14 and a on 30");

    expectKey(map, XKB_KEY_BackSpace, 14, false, "BackSpace");
    expectKey(map, XKB_KEY_Return, 28, false, "Return");
    expectKey(map, XKB_KEY_Tab, 15, false, "Tab");
    expectKey(map, XKB_KEY_Escape, 1, false, "Escape");
    expectKey(map, XKB_KEY_Left, 105, false, "Left");
    expectKey(map, XKB_KEY_Right, 106, false, "Right");
    expectKey(map, XKB_KEY_Up, 103, false, "Up");
    expectKey(map, XKB_KEY_Down, 108, false, "Down");
    expectKey(map, XKB_KEY_space, 57, false, "space");
    expectKey(map, XKB_KEY_Control_L, 29, false, "Control_L");
    expectKey(map, XKB_KEY_Alt_L, 56, false, "Alt_L");
    expectKey(map, XKB_KEY_Super_L, 125, false, "Super_L");
    expectKey(map, XKB_KEY_Shift_L, 42, false, "Shift_L");

    const char *letters = "qwertyuiopasdfghjklzxcvbnm";
    const uint32_t letterCodes[] = {16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 30, 31, 32, 33, 34,
                                    35, 36, 37, 38, 44, 45, 46, 47, 48, 49, 50};
    for (int i = 0; letters[i]; ++i) {
        const xkb_keysym_t lower = xkb_utf32_to_keysym(uint32_t(letters[i]));
        const xkb_keysym_t upper = xkb_utf32_to_keysym(uint32_t(letters[i] - 32));
        char name[8] = {letters[i], 0};
        expectKey(map, lower, letterCodes[i], false, name);
        name[0] = char(letters[i] - 32);
        expectKey(map, upper, letterCodes[i], true, name);
    }

    const char *digits = "1234567890";
    for (int i = 0; digits[i]; ++i) {
        char name[8] = {digits[i], 0};
        expectKey(map, xkb_utf32_to_keysym(uint32_t(digits[i])), uint32_t(i == 9 ? 11 : 2 + i), false, name);
    }

    struct Punct {
        char32_t ch;
        uint32_t code;
        bool shift;
        const char *name;
    };
    const Punct punct[] = {
        {'-', 12, false, "-"}, {'=', 13, false, "="}, {'[', 26, false, "["}, {']', 27, false, "]"},
        {'\\', 43, false, "\\"}, {';', 39, false, ";"}, {'\'', 40, false, "'"}, {',', 51, false, ","},
        {'.', 52, false, "."}, {'/', 53, false, "/"}, {'`', 41, false, "`"}, {'!', 2, true, "!"},
        {'@', 3, true, "@"}, {'#', 4, true, "#"}, {'$', 5, true, "$"}, {'%', 6, true, "%"},
        {'^', 7, true, "^"}, {'&', 8, true, "&"}, {'*', 9, true, "*"}, {'(', 10, true, "("},
        {')', 11, true, ")"}, {'_', 12, true, "_"}, {'+', 13, true, "+"}, {'{', 26, true, "{"},
        {'}', 27, true, "}"}, {'|', 43, true, "|"}, {':', 39, true, ":"}, {'"', 40, true, "\""},
        {'<', 51, true, "<"}, {'>', 52, true, ">"}, {'?', 53, true, "?"}, {'~', 41, true, "~"},
    };
    for (const Punct &item : punct)
        expectKey(map, xkb_utf32_to_keysym(item.ch), item.code, item.shift, item.name);

    // Nothing typed as text may sit on BackSpace, Tab, Enter, Escape, or a modifier.
    const uint32_t reserved[] = {1, 14, 15, 28, 29, 42, 54, 56, 58, 97, 100, 103, 105, 106, 108, 125, 126};
    const char *text = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
                       "-/:;()$&@\".,?!'[]{}#%^*+=_\\|~<>`";
    for (const char *p = text; *p; ++p) {
        const EvdevKey key = map.key(xkb_utf32_to_keysym(uint32_t(*p)));
        for (uint32_t code : reserved) {
            if (key.code != code)
                continue;
            std::fprintf(stderr, "FAIL '%c' uses reserved evdev %u\n", *p, code);
            ++g_failed;
        }
    }

    // Symbols that are not on the US keyboard still must not become "1" or BackSpace.
    const uint32_t extras[] = {0x20AC, 0x00A3, 0x00A5, 0x2022, 0x00E9, 0x00F1, 0x00E0, 0x00E7, 0x1F600};
    xkb_keysym_t extraSym[sizeof extras / sizeof extras[0]];
    for (unsigned i = 0; i < sizeof extras / sizeof extras[0]; ++i) {
        extraSym[i] = xkb_utf32_to_keysym(extras[i]);
        expect(extraSym[i] != XKB_KEY_NoSymbol && map.ensure(extraSym[i]), "extra symbol gets a key");
        expect(!map.ensure(extraSym[i]), "a second ensure does not rebuild the map");
    }
    for (xkb_keysym_t keysym : extraSym) {
        const EvdevKey key = map.key(keysym);
        const bool reserved = key.code == 1 || key.code == 14 || key.code == 15 || key.code == 28 || key.code == 2;
        expect(key && !key.shift && !reserved && key.code != 146 && key.code != 160, "extra symbol avoids typing keys");
    }
    expect(map.key(XKB_KEY_BackSpace).code == 14, "extra symbols left BackSpace alone");
    expect(map.key(XKB_KEY_1).code == 2, "extra symbols left 1 alone");
    // More symbols than spare keys: the newest still types, and BackSpace stays put.
    xkb_keysym_t newest = XKB_KEY_NoSymbol;
    for (uint32_t cp = 0x1F601; cp < 0x1F620; ++cp) {
        newest = xkb_utf32_to_keysym(cp);
        map.ensure(newest);
    }
    expect(map.key(newest) && map.key(XKB_KEY_BackSpace).code == 14, "spare keys rotate without moving BackSpace");

    const std::string textMap = map.keymapText();
    xkb_context *context = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    xkb_keymap *compiled = xkb_keymap_new_from_string(context, textMap.c_str(), XKB_KEYMAP_FORMAT_TEXT_V1,
                                                      XKB_KEYMAP_COMPILE_NO_FLAGS);
    if (!compiled) {
        std::fprintf(stderr, "FAIL keymap did not compile:\n%s\n", textMap.c_str());
        return 1;
    }
    xkb_state *state = xkb_state_new(compiled);
    auto typed = [&](uint32_t evdev) { return xkb_state_key_get_one_sym(state, evdev + 8); };
    expect(typed(14) == XKB_KEY_BackSpace, "compiled map: BackSpace");
    expect(typed(2) == XKB_KEY_1, "compiled map: 1");
    expect(typed(30) == XKB_KEY_a, "compiled map: a");
    expect(typed(28) == XKB_KEY_Return, "compiled map: Return");
    expect(typed(15) == XKB_KEY_Tab, "compiled map: Tab");
    expect(typed(1) == XKB_KEY_Escape, "compiled map: Escape");
    expect(typed(57) == XKB_KEY_space, "compiled map: space");
    xkb_state_update_mask(state, 1, 0, 0, 0, 0, 0);
    expect(xkb_state_key_get_one_sym(state, 30 + 8) == XKB_KEY_A, "compiled map: Shift+a is A");
    expect(xkb_state_key_get_one_sym(state, 2 + 8) == XKB_KEY_exclam, "compiled map: Shift+1 is !");
    expect(xkb_state_key_get_one_sym(state, 6 + 8) == XKB_KEY_percent, "compiled map: Shift+5 is %");
    expect(xkb_keymap_mod_get_index(compiled, XKB_MOD_NAME_SHIFT) == 0, "Shift mask is bit 0");
    expect(xkb_keymap_mod_get_index(compiled, XKB_MOD_NAME_CTRL) == 2, "Control mask is bit 2");
    expect(xkb_keymap_mod_get_index(compiled, XKB_MOD_NAME_ALT) == 3, "Alt mask is bit 3");
    expect(xkb_keymap_mod_get_index(compiled, XKB_MOD_NAME_LOGO) == 6, "Super mask is bit 6");

    xkb_state_unref(state);
    xkb_keymap_unref(compiled);
    xkb_context_unref(context);

    if (g_failed) {
        std::fprintf(stderr, "%d checks failed\n", g_failed);
        return 1;
    }
    std::puts("all keys match a US keyboard");
    return 0;
}
