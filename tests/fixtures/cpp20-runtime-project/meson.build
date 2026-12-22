project('dunit-cpp20-runtime', ['c', 'cpp'], meson_version: '>=1.3')

mode = get_option('default_library') == 'static' ? 'static' : 'dynamic'
bridge = library('dunit_runtime_meson_bridge', 'bridge.cpp', soversion: '1')
executable('cpp20_runtime_project', ['main.cpp', 'arguments.c'],
  link_with: bridge,
  cpp_args: ['-DRUNTIME_PROJECT_MODE="meson ' + mode + '"'])
