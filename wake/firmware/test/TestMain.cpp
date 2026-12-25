// Runs the RigWake PC tests. Usage: tests.exe [part of a test name]
#include <cstdio>
#include <cstring>
#include <exception>
#include <string>
#include <vector>

#include "TinyTest.h"

namespace tt {
namespace {

int g_failures = 0;

// Records a test that threw instead of finishing.
void failOnException(const char* what) {
  ++g_failures;
  std::printf("  threw: %s\n", what);
}

}  // namespace

std::vector<TestCase>& registry() {
  static std::vector<TestCase> tests;
  return tests;
}

void fail(const char* file, int line, const std::string& message) {
  ++g_failures;
  std::printf("  %s:%d: %s\n", file, line, message.c_str());
}

}  // namespace tt

int main(int argc, char** argv) {
  // Unbuffered, so the output so far still shows if a sanitizer trap kills the run.
  std::setvbuf(stdout, nullptr, _IONBF, 0);
  const char* filter = argc > 1 ? argv[1] : "";
  int run = 0;
  int failed = 0;
  for (const tt::TestCase& test : tt::registry()) {
    if (std::strstr(test.name, filter) == nullptr) continue;
    ++run;
    const int before = tt::g_failures;
    // An exception fails this test only; the run carries on with the next one.
    try {
      test.fn();
    } catch (const std::exception& e) {
      tt::failOnException(e.what());
    } catch (...) {
      tt::failOnException("unknown exception");
    }
    if (tt::g_failures != before) {
      ++failed;
      std::printf("FAIL %s\n", test.name);
    }
  }
  if (run == 0) {
    std::printf("No tests matched \"%s\".\n", filter);
    return 1;
  }
  if (failed > 0) {
    std::printf("%d of %d tests failed.\n", failed, run);
    return 1;
  }
  std::printf("All %d tests passed.\n", run);
  return 0;
}
