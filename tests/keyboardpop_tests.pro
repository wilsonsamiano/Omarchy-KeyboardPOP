QT += core gui qml quick testlib network
CONFIG += c++17 testcase
TARGET = keyboardpop_tests
TEMPLATE = app

INCLUDEPATH += ../src

HEADERS += ../src/backend.h ../src/dictionary.h ../src/keyboardview.h ../src/personal.h ../src/swipe.h \
           ../src/tapfilter.h ../src/textsink.h ../src/theme.h ../src/translator.h
SOURCES += keyboardpop_tests.cpp ../src/backend.cpp ../src/dictionary.cpp ../src/keyboardview.cpp \
           ../src/personal.cpp ../src/swipe.cpp ../src/tapfilter.cpp ../src/theme.cpp ../src/translator.cpp

# The word lists, straight from the source tree.
DEFINES += DATA_DIR=\\\"$$PWD/../src/data\\\"
