project('dunit_cpp20_bootstrap', ['c', 'cpp'], meson_version: '>=1.3')

if not meson.is_cross_build() or host_machine.system() != 'dunit' or meson.get_compiler('cpp').get_id() != 'clang'
  error('Configure with the generated Dunit C++20 Meson cross file')
endif

# The bootstrap takes quoted project-local headers, not extra search paths.
project_math = static_library('project_math', 'bridge.c', 'arithmetic.cpp',
  implicit_include_directories: false)
executable('cpp20_sdk', 'main.cpp', link_with: project_math,
  implicit_include_directories: false)
