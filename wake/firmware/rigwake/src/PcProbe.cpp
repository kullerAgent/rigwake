#include "PcProbe.h"

#include <NetworkClient.h>
#include <WiFi.h>
#include <esp_netif_net_stack.h>
#include <lwip/etharp.h>
#include <lwip/netif.h>
#include <lwip/tcpip.h>
#include <ping/ping_sock.h>

#include <cstring>

#include "Log.h"
#include "ProbePlan.h"

namespace rw {
namespace {

constexpr uint32_t kTaskStack = 6144;
constexpr size_t kBatch = 8;                // below the ARP table's 10 entries
constexpr uint32_t kBatchWaitMs = 100;      // after each batch, before reading the table
constexpr uint32_t kSweepBudgetMs = 4000;
constexpr uint32_t kLateReplyMs = 300;      // a sleeping PC's card may answer late
constexpr uint32_t kSingleCheckMs = 1000;

ip4_addr_t toLwip(uint32_t ip) {
  ip4_addr_t a;
  IP4_ADDR(&a, (ip >> 24) & 0xff, (ip >> 16) & 0xff, (ip >> 8) & 0xff, ip & 0xff);
  return a;
}

uint32_t fromLwip(const ip4_addr_t* a) {
  return static_cast<uint32_t>(ip4_addr1(a)) << 24 | static_cast<uint32_t>(ip4_addr2(a)) << 16 |
         static_cast<uint32_t>(ip4_addr3(a)) << 8 | ip4_addr4(a);
}

IPAddress toArduino(uint32_t ip) { return IPAddress(ip >> 24, (ip >> 16) & 0xff, (ip >> 8) & 0xff, ip & 0xff); }

uint32_t hostOrder(const IPAddress& a) {
  return static_cast<uint32_t>(a[0]) << 24 | static_cast<uint32_t>(a[1]) << 16 | static_cast<uint32_t>(a[2]) << 8 | a[3];
}

struct netif* staNetif() {
  esp_netif_t* esp = WiFi.STA.netif();
  return esp == nullptr ? nullptr : static_cast<struct netif*>(esp_netif_get_netif_impl(esp));
}

void sendArp(struct netif* nif, const uint32_t* ips, size_t count) {
  LOCK_TCPIP_CORE();
  for (size_t i = 0; i < count; ++i) {
    const ip4_addr_t a = toLwip(ips[i]);
    etharp_request(nif, &a);
  }
  UNLOCK_TCPIP_CORE();
}

void clearArp(struct netif* nif) {
  LOCK_TCPIP_CORE();
  etharp_cleanup_netif(nif);
  UNLOCK_TCPIP_CORE();
}

// Looks in the ARP table for the PC's MAC (nullptr: any MAC); `only` limits it
// to one address.
bool findInTable(struct netif* nif, const uint8_t* mac, uint32_t only, uint32_t& foundIp) {
  bool found = false;
  LOCK_TCPIP_CORE();
  for (size_t i = 0; i < ARP_TABLE_SIZE && !found; ++i) {
    ip4_addr_t* ip = nullptr;
    struct netif* n = nullptr;
    struct eth_addr* eth = nullptr;
    if (etharp_get_entry(i, &ip, &n, &eth) && n == nif && (mac == nullptr || std::memcmp(eth->addr, mac, 6) == 0)) {
      const uint32_t h = fromLwip(ip);
      if (only == 0 || h == only) {
        foundIp = h;
        found = true;
      }
    }
  }
  UNLOCK_TCPIP_CORE();
  return found;
}

bool checkOne(struct netif* nif, const uint8_t* mac, uint32_t ip) {
  sendArp(nif, &ip, 1);
  uint32_t found = 0;
  for (uint32_t waited = 0; waited < kSingleCheckMs; waited += 50) {
    delay(50);
    if (findInTable(nif, mac, ip, found)) return true;
    if (waited == 500) sendArp(nif, &ip, 1);  // one retry
  }
  return false;
}

bool sweep(struct netif* nif, const uint8_t* mac, uint32_t boxIp, uint32_t mask, uint32_t& foundIp) {
  SweepPlan plan(boxIp, mask);
  uint32_t batch[kBatch];
  const uint32_t start = millis();
  for (size_t n; (n = plan.next(batch, kBatch)) > 0;) {
    sendArp(nif, batch, n);
    delay(kBatchWaitMs);
    if (findInTable(nif, mac, 0, foundIp)) return true;
    if (millis() - start >= kSweepBudgetMs) break;
  }
  delay(kLateReplyMs);
  return findInTable(nif, mac, 0, foundIp);
}

bool portOpen(uint32_t ip) {
  NetworkClient client;
  const bool ok = client.connect(toArduino(ip), PcProbe::kRigDeckPort, 1000);
  client.stop();
  return ok;
}

// Silence only means "off" if the network worked the whole time: Wi-Fi still
// up on the same address, and the router answering a fresh ARP request now.
// Otherwise a Wi-Fi drop during a probe would read as "off", and a Turn on
// would press a running PC.
bool networkAnswered(struct netif* nif, uint32_t box, uint32_t mask) {
  if (WiFi.status() != WL_CONNECTED) return false;
  if (hostOrder(WiFi.localIP()) != box || hostOrder(WiFi.subnetMask()) != mask) return false;
  const uint32_t gateway = hostOrder(WiFi.gatewayIP());
  if (gateway == 0) return false;
  clearArp(nif);
  return checkOne(nif, nullptr, gateway);
}

}  // namespace

bool PcProbe::begin() {
  requests_ = xQueueCreate(4, sizeof(ProbeRequest));
  results_ = xQueueCreate(4, sizeof(ProbeResult));
  pingDone_ = xSemaphoreCreateBinary();
  if (requests_ == nullptr || results_ == nullptr || pingDone_ == nullptr) return false;
  return xTaskCreatePinnedToCore(&PcProbe::taskEntry, "probe", kTaskStack, this, 1, nullptr, 1) == pdPASS;
}

bool PcProbe::start(const ProbeRequest& request) {
  return requests_ != nullptr && xQueueSend(requests_, &request, 0) == pdTRUE;
}

bool PcProbe::takeResult(ProbeResult& out) { return results_ != nullptr && xQueueReceive(results_, &out, 0) == pdTRUE; }

void PcProbe::taskEntry(void* self) { static_cast<PcProbe*>(self)->run(); }

void PcProbe::run() {
  ProbeRequest request;
  for (;;) {
    if (xQueueReceive(requests_, &request, portMAX_DELAY) != pdTRUE) continue;
    ProbeResult result;
    result.id = request.id;
    result.targetGen = request.targetGen;
    const uint32_t start = millis();
    probe(request, result);
    result.ms = millis() - start;
    // The main loop takes results every few ms; wait rather than lose one.
    while (xQueueSend(results_, &result, pdMS_TO_TICKS(1000)) != pdTRUE) {
    }
  }
}

void PcProbe::probe(const ProbeRequest& request, ProbeResult& result) {
  ProbeFacts& facts = result.facts;
  facts.wifiUp = WiFi.status() == WL_CONNECTED;
  facts.macKnown = request.macSet;
  if (!facts.wifiUp || !facts.macKnown) return;

  struct netif* nif = staNetif();
  if (nif == nullptr) {
    facts.failed = true;
    return;
  }
  const uint32_t box = hostOrder(WiFi.localIP());
  const uint32_t mask = hostOrder(WiFi.subnetMask());
  if (request.fixedIp == 0 && SweepPlan(box, mask).size() == 0) {
    facts.failed = true;  // no subnet to search
    return;
  }

  // Fresh answers only: lwIP's cached entries could be minutes old.
  clearArp(nif);

  uint32_t found = 0;
  if (request.fixedIp != 0) {
    if (checkOne(nif, request.mac, request.fixedIp)) found = request.fixedIp;
  } else {
    if (request.lastSeenIp != 0 && (request.lastSeenIp & mask) == (box & mask) &&
        checkOne(nif, request.mac, request.lastSeenIp)) {
      found = request.lastSeenIp;
    }
    const uint8_t sweeps = request.kind == ProbeKind::kFull ? 2 : 1;
    while (found == 0 && result.sweeps < sweeps) {
      ++result.sweeps;
      sweep(nif, request.mac, box, mask, found);
    }
  }
  if (found != 0) {
    facts.found = true;
    result.foundIp = found;
    bool pingFailed = false;
    facts.pingAnswered = ping(found, pingFailed);
    if (!facts.pingAnswered) facts.portAnswered = portOpen(found);
    if (pingFailed && !facts.portAnswered) facts.failed = true;
  }
  // Every outcome that can read as "off" (not found, or found but silent).
  if (!facts.failed && !facts.pingAnswered && !facts.portAnswered && !networkAnswered(nif, box, mask)) {
    facts.failed = true;
  }
}

bool PcProbe::ping(uint32_t ip, bool& failed) {
  esp_ping_config_t config = ESP_PING_DEFAULT_CONFIG();
  config.count = 3;
  config.interval_ms = 100;
  config.timeout_ms = 1000;
  config.data_size = 32;
  IP_ADDR4(&config.target_addr, (ip >> 24) & 0xff, (ip >> 16) & 0xff, (ip >> 8) & 0xff, ip & 0xff);

  esp_ping_callbacks_t callbacks = {};
  callbacks.cb_args = this;
  callbacks.on_ping_success = [](esp_ping_handle_t, void* self) { static_cast<PcProbe*>(self)->pingReplies_.fetch_add(1); };
  callbacks.on_ping_end = [](esp_ping_handle_t, void* self) { xSemaphoreGive(static_cast<PcProbe*>(self)->pingDone_); };

  esp_ping_handle_t session = nullptr;
  if (esp_ping_new_session(&config, &callbacks, &session) != ESP_OK) {
    failed = true;
    return false;
  }
  xSemaphoreTake(pingDone_, 0);  // drop a late signal from an earlier session
  pingReplies_.store(0);
  if (esp_ping_start(session) != ESP_OK) {
    failed = true;
  } else if (xSemaphoreTake(pingDone_, pdMS_TO_TICKS(6000)) != pdTRUE) {
    failed = true;
    logLine("probe ping did not finish");
  }
  esp_ping_stop(session);
  esp_ping_delete_session(session);
  return pingReplies_.load() > 0;
}

}  // namespace rw
