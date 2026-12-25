// A tiny test runner for the RigWake firmware's PC tests. Standard C++17 only.
//
//   TEST(name) { CHECK(cond); CHECK_EQ(actual, expected); }
//
// TestMain.cpp runs every TEST, or only those whose name contains argv[1].
#pragma once

#include <cstddef>
#include <string>
#include <type_traits>
#include <vector>

namespace tt {

using TestFn = void (*)();

struct TestCase {
  const char* name;
  TestFn fn;
};

std::vector<TestCase>& registry();

struct Registrar {
  Registrar(const char* name, TestFn fn) { registry().push_back(TestCase{name, fn}); }
};

// Records a failed check in the running test and prints it.
void fail(const char* file, int line, const std::string& message);

template <typename T>
constexpr bool kIsCString =
    std::is_same_v<std::decay_t<T>, const char*> || std::is_same_v<std::decay_t<T>, char*>;

// Compares integers of mixed signedness by value, everything else with ==.
template <typename A, typename B>
bool equal(const A& a, const B& b) {
  static_assert(!(kIsCString<A> && kIsCString<B>),
                "CHECK_EQ on two C strings would compare addresses: wrap one in std::string");
  constexpr bool kIntegers = std::is_integral_v<A> && std::is_integral_v<B> &&
                             !std::is_same_v<A, bool> && !std::is_same_v<B, bool>;
  if constexpr (kIntegers && std::is_signed_v<A> && !std::is_signed_v<B>) {
    return a >= 0 && static_cast<std::make_unsigned_t<A>>(a) == b;
  } else if constexpr (kIntegers && !std::is_signed_v<A> && std::is_signed_v<B>) {
    return b >= 0 && a == static_cast<std::make_unsigned_t<B>>(b);
  } else {
    return a == b;
  }
}

template <typename T>
std::string show(const T& value) {
  if constexpr (std::is_same_v<T, bool>) {
    return value ? "true" : "false";
  } else if constexpr (std::is_enum_v<T>) {
    return "enum " + std::to_string(static_cast<long long>(value));
  } else if constexpr (std::is_integral_v<T>) {
    return std::to_string(value);
  } else if constexpr (std::is_pointer_v<T> && std::is_convertible_v<T, const char*>) {
    return value == nullptr ? std::string("(null)") : "\"" + std::string(value) + "\"";
  } else if constexpr (std::is_same_v<T, std::nullptr_t>) {
    // Before the string branch: std::string(nullptr) would throw.
    return "nullptr";
  } else if constexpr (std::is_convertible_v<const T&, std::string>) {
    return "\"" + std::string(value) + "\"";
  } else {
    return "(value)";
  }
}

}  // namespace tt

#define TT_CONCAT_INNER(a, b) a##b
#define TT_CONCAT(a, b) TT_CONCAT_INNER(a, b)

#define TEST(name)                                                  \
  static void name();                                               \
  static ::tt::Registrar TT_CONCAT(name, _registrar)(#name, &name); \
  static void name()

#define CHECK(cond)                                                    \
  do {                                                                 \
    if (!(cond)) ::tt::fail(__FILE__, __LINE__, "CHECK(" #cond ")");   \
  } while (0)

#define CHECK_EQ(actual, expected)                                              \
  do {                                                                          \
    const auto& tt_actual = (actual);                                           \
    const auto& tt_expected = (expected);                                       \
    if (!::tt::equal(tt_actual, tt_expected)) {                                 \
      ::tt::fail(__FILE__, __LINE__,                                            \
                 std::string("CHECK_EQ(" #actual ", " #expected "): got ") +    \
                     ::tt::show(tt_actual) + ", want " + ::tt::show(tt_expected)); \
    }                                                                           \
  } while (0)
