cmake_minimum_required(VERSION 3.22.1)
project(pocketperiph_opus LANGUAGES C)
include(FetchContent)
FetchContent_Declare(opus
    URL https://downloads.xiph.org/releases/opus/opus-1.5.2.tar.gz
    URL_HASH SHA256=65c1d2f78b9f2fb20082c38cbe47c951ad5839345876e46941612ee87f9a7ce1)
FetchContent_MakeAvailable(opus)
target_compile_options(opus PRIVATE $<$<CONFIG:Debug>:-O2>)
add_library(pocketperiph_opus SHARED encoder.c)
target_link_libraries(pocketperiph_opus PRIVATE Opus::opus)
