#include "http.h"

#include <mbedtls/net_sockets.h>
#include <mbedtls/pk.h>
#include <mbedtls/ssl.h>
#include <mbedtls/x509_crt.h>

#include <algorithm>
#include <cstdlib>
#include <cstring>

namespace hemu {

static const size_t kLongestAnswer = 16 * 1024 * 1024;
static const int kConnectTimeout = 5000;
static const char kNoAnswer[] = "The server does not answer";

bool parse_response(const Bytes& data, bool ended, Response& out) {
  static const char end[] = "\r\n\r\n";
  auto head_end = std::search(data.begin(), data.end(), end, end + 4);
  if (head_end == data.end()) return false;
  std::string head(data.begin(), head_end);
  size_t space = head.find(' ');
  if (space == std::string::npos) return false;
  out.status = atoi(head.c_str() + space);

  std::transform(head.begin(), head.end(), head.begin(), [](char c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; });
  auto body = head_end + 4;
  size_t have = size_t(data.end() - body);
  size_t length = head.find("\r\ncontent-length:");
  if (length == std::string::npos) {
    if (!ended) return false;
  } else {
    size_t wanted = strtoul(head.c_str() + length + 17, nullptr, 10);
    if (have < wanted) return false;
    have = wanted;
  }
  out.body.assign(body, body + std::ptrdiff_t(have));
  return true;
}

static std::string request(const std::string& target) {
  return "GET " + target + " HTTP/1.1\r\nHost: hemulator\r\nConnection: close\r\n\r\n";
}

// `receive` gives the number of bytes, 0 at the end, or less for an error
template <class Receive>
static Result<Response> read_response(Receive receive) {
  Bytes data;
  Response response;
  uint8_t part[4096];
  while (data.size() < kLongestAnswer) {
    int got = receive(part, sizeof part);
    if (got > 0) data.insert(data.end(), part, part + got);
    if (parse_response(data, got == 0, response)) return response;
    if (got <= 0) break;
  }
  return Result<Response>::failed(kNoAnswer);
}

Result<Response> get(const Address& address, const std::string& target, int timeout_ms) {
  Tcp tcp;
  std::string text = request(target);
  if (!tcp.connect(address, kConnectTimeout) ||
      !tcp.send(reinterpret_cast<const uint8_t*>(text.data()), text.size(), timeout_ms)) {
    return Result<Response>::failed(kNoAnswer);
  }
  return read_response([&](uint8_t* out, size_t size) { return tcp.receive(out, size, timeout_ms); });
}

namespace {

struct Wire {
  Tcp tcp;
  int timeout_ms;
};

int wire_send(void* context, const unsigned char* data, size_t length) {
  auto wire = static_cast<Wire*>(context);
  int sent = wire->tcp.send_some(data, length, wire->timeout_ms);
  return sent > 0 ? sent : MBEDTLS_ERR_NET_SEND_FAILED;
}

int wire_receive(void* context, unsigned char* out, size_t length) {
  auto wire = static_cast<Wire*>(context);
  int got = wire->tcp.receive(out, length, wire->timeout_ms);
  return got >= 0 ? got : MBEDTLS_ERR_NET_RECV_FAILED;
}

// All that a connection with TLS needs, freed in any case
struct Tls {
  mbedtls_ssl_context ssl;
  mbedtls_ssl_config config;
  mbedtls_x509_crt own, server;
  mbedtls_pk_context key;
  Wire wire;

  Tls() {
    mbedtls_ssl_init(&ssl);
    mbedtls_ssl_config_init(&config);
    mbedtls_x509_crt_init(&own);
    mbedtls_x509_crt_init(&server);
    mbedtls_pk_init(&key);
  }
  ~Tls() {
    mbedtls_ssl_free(&ssl);
    mbedtls_ssl_config_free(&config);
    mbedtls_x509_crt_free(&own);
    mbedtls_x509_crt_free(&server);
    mbedtls_pk_free(&key);
  }
};

const unsigned char* pem(const std::string& text) { return reinterpret_cast<const unsigned char*>(text.c_str()); }

}  // namespace

Result<Response> get_secure(const Address& address, const std::string& target, int timeout_ms,
                            const Identity& identity, const std::string& server_certificate) {
  auto failed = [](const char* why) { return Result<Response>::failed(why); };
  Tls tls;
  if (mbedtls_x509_crt_parse(&tls.own, pem(identity.certificate), identity.certificate.size() + 1) != 0 ||
      mbedtls_x509_crt_parse(&tls.server, pem(server_certificate), server_certificate.size() + 1) != 0 ||
      mbedtls_pk_parse_key(&tls.key, pem(identity.key), identity.key.size() + 1, nullptr, 0, random_for_mbedtls,
                           nullptr) != 0 ||
      mbedtls_ssl_config_defaults(&tls.config, MBEDTLS_SSL_IS_CLIENT, MBEDTLS_SSL_TRANSPORT_STREAM,
                                  MBEDTLS_SSL_PRESET_DEFAULT) != 0) {
    return failed("Pair with the server again");
  }
  mbedtls_ssl_conf_rng(&tls.config, random_for_mbedtls, nullptr);
  // With 1.3, Mbed TLS wants its own random numbers
  mbedtls_ssl_conf_max_tls_version(&tls.config, MBEDTLS_SSL_VERSION_TLS1_2);
  // The certificate is compared below instead, before anything is sent
  mbedtls_ssl_conf_authmode(&tls.config, MBEDTLS_SSL_VERIFY_NONE);
  if (mbedtls_ssl_conf_own_cert(&tls.config, &tls.own, &tls.key) != 0 ||
      mbedtls_ssl_setup(&tls.ssl, &tls.config) != 0 || mbedtls_ssl_set_hostname(&tls.ssl, nullptr) != 0) {
    return failed("No secure connection could be made");
  }
  tls.wire.timeout_ms = timeout_ms;
  if (!tls.wire.tcp.connect(address, kConnectTimeout)) return failed(kNoAnswer);
  mbedtls_ssl_set_bio(&tls.ssl, &tls.wire, wire_send, wire_receive, nullptr);
  if (mbedtls_ssl_handshake(&tls.ssl) != 0) return failed("No secure connection could be made");
  const mbedtls_x509_crt* peer = mbedtls_ssl_get_peer_cert(&tls.ssl);
  if (!peer || peer->raw.len != tls.server.raw.len || memcmp(peer->raw.p, tls.server.raw.p, peer->raw.len) != 0) {
    return failed("This is not the server that was paired. Pair with it again.");
  }
  std::string text = request(target);
  for (size_t sent = 0; sent < text.size();) {
    int count = mbedtls_ssl_write(&tls.ssl, pem(text) + sent, text.size() - sent);
    if (count <= 0) return failed(kNoAnswer);
    sent += size_t(count);
  }
  return read_response([&](uint8_t* out, size_t size) {
    int got = mbedtls_ssl_read(&tls.ssl, out, size);
    return got == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY ? 0 : got;
  });
}

static std::string without_entities(const std::string& text) {
  static const std::pair<const char*, char> names[] = {
      {"&lt;", '<'}, {"&gt;", '>'}, {"&quot;", '"'}, {"&apos;", '\''}, {"&#39;", '\''}, {"&amp;", '&'}};
  std::string out;
  for (size_t i = 0; i < text.size();) {
    bool found = false;
    for (auto& [name, character] : names) {
      if (text.compare(i, strlen(name), name) == 0) {
        out += character;
        i += strlen(name);
        found = true;
        break;
      }
    }
    if (!found) out += text[i++];
  }
  return out;
}

std::vector<std::string> xml_parts(const std::string& xml, const std::string& name) {
  const std::string start = "<" + name + ">", end = "</" + name + ">";
  std::vector<std::string> parts;
  size_t at = 0;
  while ((at = xml.find(start, at)) != std::string::npos) {
    at += start.size();
    size_t to = xml.find(end, at);
    if (to == std::string::npos) break;
    parts.push_back(xml.substr(at, to - at));
    at = to;
  }
  return parts;
}

std::string xml_value(const std::string& xml, const std::string& name) {
  auto parts = xml_parts(xml, name);
  return parts.empty() ? "" : without_entities(parts.front());
}

std::string xml_attribute(const std::string& xml, const std::string& name) {
  const std::string start = " " + name + "=\"";
  size_t at = xml.find(start);
  if (at == std::string::npos) return "";
  at += start.size();
  size_t to = xml.find('"', at);
  return to == std::string::npos ? "" : without_entities(xml.substr(at, to - at));
}

}  // namespace hemu
