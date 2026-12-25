#include <cstdint>
#include <string>
#include <vector>

#include "Parse.h"
#include "Text.h"
#include "TinyTest.h"

namespace {

std::string hexOf(const std::string& text) {
  return rw::toHex(reinterpret_cast<const uint8_t*>(text.data()), text.size());
}

bool wifi(const std::string& ssid, const std::string& password) {
  std::string s;
  std::string p;
  return rw::parseWifiFields(hexOf(ssid), hexOf(password), s, p) && s == ssid && p == password;
}

}  // namespace

TEST(parse_split_words) {
  const std::vector<std::string> words = rw::splitWords("  set   pcmac aa:bb ");
  CHECK_EQ(words.size(), 3);
  CHECK_EQ(words[0], "set");
  CHECK_EQ(words[1], "pcmac");
  CHECK_EQ(words[2], "aa:bb");
  CHECK_EQ(rw::splitWords("").size(), 0);
  CHECK_EQ(rw::splitWords("   ").size(), 0);
}

TEST(parse_mac_accepts_colons_dashes_and_case) {
  uint8_t mac[6] = {};
  CHECK(rw::parseMac("02:00:5e:10:AA:ff", mac));
  CHECK_EQ(rw::toHex(mac, 6), "02005e10aaff");
  CHECK(rw::parseMac("02-00-5E-10-aa-FF", mac));
  CHECK_EQ(rw::toHex(mac, 6), "02005e10aaff");
}

TEST(parse_mac_rejects_bad_text) {
  uint8_t mac[6] = {};
  CHECK(!rw::parseMac("02:00:5e:10:aa", mac));
  CHECK(!rw::parseMac("02:00:5e:10:aa:ff:01", mac));
  CHECK(!rw::parseMac("02:00-5e:10:aa:ff", mac));
  CHECK(!rw::parseMac("02.00.5e.10.aa.ff", mac));
  CHECK(!rw::parseMac("02:00:5e:10:aa:fg", mac));
  CHECK(!rw::parseMac("0200:5e:10:aa:ff:", mac));
  CHECK_EQ(rw::toHex(mac, 6), "000000000000");  // untouched by the failures
}

TEST(parse_mac_rejects_zero_and_multicast) {
  uint8_t mac[6] = {0x02, 0x00, 0x5e, 0x10, 0xaa, 0xff};
  CHECK(!rw::parseMac("00:00:00:00:00:00", mac));
  CHECK(!rw::parseMac("03:00:5e:10:aa:ff", mac));  // the multicast bit set
  CHECK(!rw::parseMac("ff:ff:ff:ff:ff:ff", mac));  // broadcast
  CHECK_EQ(rw::toHex(mac, 6), "02005e10aaff");     // untouched by the failures
  // Locally administered (bit 1 of the first byte) is fine.
  CHECK(rw::parseMac("02:00:5e:00:00:01", mac));
  CHECK_EQ(rw::toHex(mac, 6), "02005e000001");
}

TEST(parse_ipv4) {
  uint8_t ip[4] = {};
  CHECK(rw::parseIpv4("192.0.2.7", ip));
  CHECK_EQ(ip[0], 192);
  CHECK_EQ(ip[1], 0);
  CHECK_EQ(ip[2], 2);
  CHECK_EQ(ip[3], 7);
  CHECK(rw::parseIpv4("255.255.255.255", ip));
  CHECK(rw::parseIpv4("0.0.0.0", ip));
}

TEST(parse_ipv4_rejects_bad_text) {
  uint8_t ip[4] = {};
  CHECK(!rw::parseIpv4("", ip));
  CHECK(!rw::parseIpv4("192.0.2", ip));
  CHECK(!rw::parseIpv4("192.0.2.7.1", ip));
  CHECK(!rw::parseIpv4("192.0.2.256", ip));
  CHECK(!rw::parseIpv4("192.0.02.7", ip));
  CHECK(!rw::parseIpv4("192..2.7", ip));
  CHECK(!rw::parseIpv4("192.0.2.7.", ip));
  CHECK(!rw::parseIpv4(" 192.0.2.7", ip));
  CHECK(!rw::parseIpv4("1234.0.2.7", ip));
  CHECK(!rw::parseIpv4("auto", ip));
  CHECK_EQ(ip[0] + ip[1] + ip[2] + ip[3], 0);  // untouched by the failures
}

TEST(parse_wifi_fields) {
  CHECK(wifi("HomeNet", "correct horse"));
  CHECK(wifi("Open", ""));
  CHECK(wifi(std::string(32, 'S'), std::string(63, 'p')));
  CHECK(wifi("Net", std::string(64, 'a')));
  CHECK(wifi("Net", " !~ punctuation"));
  CHECK(wifi("Caf\xc3\xa9", "password1"));  // a UTF-8 SSID is fine
}

TEST(parse_wifi_fields_rejects_bad_values) {
  CHECK(!wifi("", "password1"));
  CHECK(!wifi(std::string(33, 'S'), "password1"));
  CHECK(!wifi("Net", "short"));
  CHECK(!wifi("Net", std::string(64, 'z')));
  CHECK(!wifi("Net", std::string(65, 'a')));
  CHECK(!wifi(std::string("N\0t", 3), "password1"));
  CHECK(!wifi("Net", "pass\tword"));
  CHECK(!wifi("Net", "pass\x7fword"));
  CHECK(!wifi("Net", "caf\xc3\xa9" "1234"));
  // Each failure empties both outputs, whichever field was bad.
  std::string s = "old";
  std::string p = "old";
  CHECK(!rw::parseWifiFields("4e6", "", s, p));
  CHECK(s.empty());
  CHECK(p.empty());
  s = "old";
  p = "old";
  CHECK(!rw::parseWifiFields("4e65", "zz", s, p));
  CHECK(s.empty());
  CHECK(p.empty());
  s = "old";
  p = "old";
  CHECK(!rw::parseWifiFields(hexOf("Net"), hexOf("short"), s, p));
  CHECK(s.empty());
  CHECK(p.empty());
}
