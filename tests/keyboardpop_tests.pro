QT += core gui qml quick testlib
CONFIG += c++17 testcase
TARGET = keyboardpop_tests
TEMPLATE = app

INCLUDEPATH += ../src

HEADERS += ../src/backend.h ../src/dictionary.h ../src/keyboardview.h ../src/personal.h ../src/swipe.h ../src/pairmodel.h \
    ../src/typinglog.h ../src/tapdecoder.h \
           ../src/textsink.h ../src/theme.h ../src/translator.h
SOURCES += keyboardpop_tests.cpp ../src/backend.cpp ../src/dictionary.cpp ../src/keyboardview.cpp \
           ../src/personal.cpp ../src/swipe.cpp ../src/pairmodel.cpp \
    ../src/typinglog.cpp ../src/tapdecoder.cpp ../src/theme.cpp ../src/translator.cpp

# The word lists, straight from the source tree.
DEFINES += DATA_DIR=\\\"$$PWD/../src/data\\\"
