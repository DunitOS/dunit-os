cmake_minimum_required(VERSION 3.24)
project(DunitCMakeStaticNative LANGUAGES C CXX)
# Do not preseed any detected compiler ABI data. A real executable
# try-compile using the selected native launchers must establish all of it.
if(NOT CMAKE_CROSSCOMPILING OR NOT CMAKE_SYSTEM_NAME STREQUAL "Dunit")
    message(FATAL_ERROR "Expected a native Dunit cross profile")
endif()
if(NOT CMAKE_C_ABI_COMPILED OR NOT CMAKE_CXX_ABI_COMPILED OR
   NOT CMAKE_SIZEOF_VOID_P EQUAL 8 OR
   NOT CMAKE_C_BYTE_ORDER STREQUAL "LITTLE_ENDIAN" OR
   NOT CMAKE_CXX_BYTE_ORDER STREQUAL "LITTLE_ENDIAN" OR
   NOT CMAKE_C_COMPILER_ABI STREQUAL "ELF" OR NOT CMAKE_CXX_COMPILER_ABI STREQUAL "ELF")
    message(FATAL_ERROR "Actual C/C++ ELF64 compiler ABI detection required")
endif()
message(STATUS "DUNIT-CMAKE-ABI: C/CXX ELF, pointer=${CMAKE_SIZEOF_VOID_P}, little-endian, real link")
# Do not claim PIE just because position-independent objects are supported.
include(CheckPIESupported)
check_pie_supported()
if(CMAKE_C_LINK_PIE_SUPPORTED OR CMAKE_CXX_LINK_PIE_SUPPORTED)
    message(FATAL_ERROR "Static native profile must not report executable PIE support")
endif()
message(STATUS "DUNIT-CMAKE-ABI: executable PIE not supported by static profile")
add_library(c_pic OBJECT c_pic.c)
set_target_properties(c_pic PROPERTIES POSITION_INDEPENDENT_CODE ON C_STANDARD 11 C_STANDARD_REQUIRED ON C_EXTENSIONS ON)
target_compile_options(c_pic PRIVATE -std=gnu11)
add_library(cxx_pic OBJECT cxx_pic.cpp)
set_target_properties(cxx_pic PROPERTIES POSITION_INDEPENDENT_CODE ON CXX_STANDARD 17 CXX_STANDARD_REQUIRED ON CXX_EXTENSIONS OFF)
target_compile_options(cxx_pic PRIVATE -std=c++17)
add_library(pic_archive STATIC $<TARGET_OBJECTS:c_pic> $<TARGET_OBJECTS:cxx_pic>)
set_target_properties(pic_archive PROPERTIES LINKER_LANGUAGE CXX)
add_executable(cmake_static_native main.cpp)
target_link_libraries(cmake_static_native PRIVATE pic_archive)
set_target_properties(cmake_static_native PROPERTIES POSITION_INDEPENDENT_CODE OFF CXX_STANDARD 20 CXX_STANDARD_REQUIRED ON CXX_EXTENSIONS OFF)
target_compile_options(cmake_static_native PRIVATE -std=c++20)
