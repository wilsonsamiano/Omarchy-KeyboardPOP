QT += core gui qml quick quickcontrols2 network

CONFIG += c++17 release link_pkgconfig
TARGET = keyboardpop
TEMPLATE = app

PKGCONFIG += wayland-client xkbcommon
LIBS += -lLayerShellQtInterface

HEADERS += \
    src/backend.h \
    src/dictionary.h \
    src/focuswatcher.h \
    src/keyboardview.h \
    src/personal.h \
    src/placement.h \
    src/swipe.h \
    src/tapgate.h \
    src/tapfilter.h \
    src/pairmodel.h \
    src/typinglog.h \
    src/tapdecoder.h \
    src/textsink.h \
    src/theme.h \
    src/touchwatcher.h \
    src/translator.h \
    src/waylandinput.h \
    src/evdevkeys.h

SOURCES += \
    src/main.cpp \
    src/evdevkeys.cpp \
    src/backend.cpp \
    src/dictionary.cpp \
    src/focuswatcher.cpp \
    src/keyboardview.cpp \
    src/personal.cpp \
    src/placement.cpp \
    src/swipe.cpp \
    src/pairmodel.cpp \
    src/typinglog.cpp \
    src/tapdecoder.cpp \
    src/tapfilter.cpp \
    src/theme.cpp \
    src/touchwatcher.cpp \
    src/translator.cpp \
    src/waylandinput.cpp

RESOURCES += src/resources.qrc

# The input-method and virtual-keyboard protocols are not in
# wayland-protocols, so they are vendored and turned into C at build time.
WAYLAND_PROTOCOLS = \
    protocols/input-method-unstable-v2.xml \
    protocols/virtual-keyboard-unstable-v1.xml

wayland_header.input = WAYLAND_PROTOCOLS
wayland_header.output = ${QMAKE_FILE_BASE}-client-protocol.h
wayland_header.commands = wayland-scanner client-header ${QMAKE_FILE_IN} ${QMAKE_FILE_OUT}
wayland_header.variable_out = GENERATED_FILES
wayland_header.CONFIG += target_predeps no_link

wayland_code.input = WAYLAND_PROTOCOLS
wayland_code.output = ${QMAKE_FILE_BASE}-protocol.c
wayland_code.commands = wayland-scanner private-code ${QMAKE_FILE_IN} ${QMAKE_FILE_OUT}
wayland_code.variable_out = SOURCES
wayland_code.depends = ${QMAKE_FILE_BASE}-client-protocol.h

QMAKE_EXTRA_COMPILERS += wayland_header wayland_code
INCLUDEPATH += $$OUT_PWD
