#include "server.h"

#include <algorithm>
#include <cstdlib>
#include <cstring>

#include "http.h"

namespace hemu {

static const int kTimeout = 10000;
// A big package is unpacked when it is started for the first time
static const int kLaunchTimeout = 180000;
// For somebody to type the PIN
static const int kPinTimeout = 300000;
static const char kPairFirst[] = "Pair with the server first";

Server::Server(std::string host, uint16_t port, Identity identity, std::string certificate)
    : host_(std::move(host)),
      port_(port),
      identity_(std::move(identity)),
      certificate_(std::move(certificate)),
      // Only names this client while it pairs
      id_(to_hex(sha256(Bytes(identity_.certificate.begin(), identity_.certificate.end()))).substr(0, 16)) {}

Result<std::string> Server::ask(const std::string& path, const std::string& query, int timeout_ms, bool secure) {
  auto failed = [](const std::string& why) { return Result<std::string>::failed(why); };
  if (secure && certificate_.empty()) return failed(kPairFirst);
  if (secure && https_port_ == 0) {
    auto info = this->info();
    if (!info) return failed(info.error);
  }
  auto address = find_address(host_, secure ? https_port_ : port_);
  if (!address) return failed(address.error);
  const std::string target = path + "?uniqueid=" + id_ + (query.empty() ? "" : "&" + query);
  auto response = secure ? get_secure(address.value, target, timeout_ms, identity_, certificate_)
                         : get(address.value, target, timeout_ms);
  if (!response) return failed(response.error);
  const std::string text(response.value.body.begin(), response.value.body.end());
  const std::string status = xml_attribute(text, "status_code");
  if (response.value.status != 200 || status != "200") {
    const std::string message = xml_attribute(text, "status_message");
    return failed(message.empty() ? "The server refused" : message);
  }
  return text;
}

Result<ServerInfo> Server::info() {
  // The port for HTTPS comes from here
  auto text = ask("/serverinfo", "", kTimeout, false);
  if (!text) return Result<ServerInfo>::failed(text.error);
  ServerInfo info;
  info.name = xml_value(text.value, "hostname");
  info.id = xml_value(text.value, "uniqueid");
  info.https_port = uint16_t(atoi(xml_value(text.value, "HttpsPort").c_str()));
  info.running = atoi(xml_value(text.value, "currentgame").c_str());
  if (info.https_port == 0) return Result<ServerInfo>::failed("This is no server for streams");
  https_port_ = info.https_port;
  return info;
}

Result<std::string> Server::pair_step(const std::string& query, int timeout_ms) {
  auto text = ask("/pair", "devicename=Hemulator&updateState=1&" + query, timeout_ms, false);
  if (text && xml_value(text.value, "paired") != "1") {
    return Result<std::string>::failed("The server did not pair");
  }
  return text;
}

static Bytes joined(std::initializer_list<Bytes> parts) {
  Bytes all;
  for (auto& part : parts) append(all, part);
  return all;
}

Result<std::string> Server::pair(const std::string& pin) {
  auto failed = [](const std::string& why) { return Result<std::string>::failed(why); };
  const std::string wrong = "The PIN was wrong";

  // 1. The certificates, and a key from the PIN that both know
  const Bytes salt = random_bytes(16);
  const Bytes own(identity_.certificate.begin(), identity_.certificate.end());
  auto text = pair_step("phrase=getservercert&salt=" + to_hex(salt) + "&clientcert=" + to_hex(own), kPinTimeout);
  if (!text) return text;
  const Bytes plain = from_hex(xml_value(text.value, "plaincert"));
  const std::string certificate(plain.begin(), plain.end());
  const Bytes server_signature = certificate_signature(certificate);
  if (server_signature.empty()) return failed("The server did not pair");
  const Bytes hash = sha256(joined({salt, Bytes(pin.begin(), pin.end())}));
  Key key;
  std::copy_n(hash.begin(), key.size(), key.begin());

  // 2. Each asks the other something
  const Bytes challenge = random_bytes(16);
  text = pair_step("clientchallenge=" + to_hex(encrypt_blocks(key, challenge)), kTimeout);
  if (!text) return text;
  const Bytes answer = decrypt_blocks(key, from_hex(xml_value(text.value, "challengeresponse")));
  if (answer.size() < 48) return failed("The server did not pair");
  const Bytes server_hash(answer.begin(), answer.begin() + 32);
  const Bytes server_challenge(answer.begin() + 32, answer.begin() + 48);

  // 3. The server shows what was in its answer. It only fits if it has the same PIN.
  const Bytes secret = random_bytes(16);
  const Bytes own_hash = sha256(joined({server_challenge, certificate_signature(identity_.certificate), secret}));
  text = pair_step("serverchallengeresp=" + to_hex(encrypt_blocks(key, own_hash)), kTimeout);
  if (!text) return text;
  const Bytes shown = from_hex(xml_value(text.value, "pairingsecret"));
  if (shown.size() <= 16) return failed("The server did not pair");
  const Bytes server_secret(shown.begin(), shown.begin() + 16), signature(shown.begin() + 16, shown.end());
  const bool fits = sha256(joined({challenge, server_signature, server_secret})) == server_hash;

  // 4. And so do we, also after a wrong PIN, so that the server need not wait for more
  text = pair_step("clientpairingsecret=" + to_hex(joined({secret, sign(identity_, secret)})), kTimeout);
  if (!fits) return failed(wrong);
  if (!is_signed_by(certificate, server_secret, signature)) return failed("The server is not who it says");
  if (!text) return failed(wrong);

  // 5. From now on the certificates are enough
  certificate_ = certificate;
  text = ask("/pair", "devicename=Hemulator&updateState=1&phrase=pairchallenge", kTimeout, true);
  if (!text || xml_value(text.value, "paired") != "1") {
    certificate_.clear();
    return failed(text ? "The server did not pair" : text.error);
  }
  return certificate;
}

bool Server::is_paired() {
  auto text = ask("/serverinfo", "", kTimeout, true);
  return text && xml_value(text.value, "PairStatus") == "1";
}

Result<std::vector<App>> Server::apps() {
  auto text = ask("/applist", "", kTimeout, true);
  if (!text) return Result<std::vector<App>>::failed(text.error);
  std::vector<App> apps;
  for (auto& part : xml_parts(text.value, "App")) {
    App app;
    app.id = atoi(xml_value(part, "ID").c_str());
    app.title = xml_value(part, "AppTitle");
    if (app.id != 0) apps.push_back(app);
  }
  return apps;
}

Result<Launched> Server::launch(int app, const VideoMode& mode) {
  auto failed = [](const std::string& why) { return Result<Launched>::failed(why); };
  auto info = this->info();
  if (!info) return failed(info.error);
  const bool resume = info.value.running == app;
  if (info.value.running != 0 && !resume) {
    auto ended = quit();
    if (!ended) return failed(ended.error);
  }
  Launched launched;
  const Bytes random = random_bytes(20);
  std::copy_n(random.begin(), 16, launched.key.begin());
  // Written with a sign, so keep it positive
  launched.key_id = big32(&random[16]) >> 1;
  const Bytes key(launched.key.begin(), launched.key.end());
  std::string query = "rikey=" + to_hex(key) + "&rikeyid=" + std::to_string(launched.key_id) +
                      "&localAudioPlayMode=0&surroundAudioInfo=196610";
  if (!resume) {
    query = "appid=" + std::to_string(app) + "&mode=" + std::to_string(mode.width) + "x" +
            std::to_string(mode.height) + "x" + std::to_string(mode.fps) + "&additionalStates=1&sops=0&" + query;
  }
  auto text = ask(resume ? "/resume" : "/launch", query, kLaunchTimeout, true);
  if (!text) return failed(text.error);
  // rtsp://address:port. The address is the one that we used already.
  const std::string url = xml_value(text.value, "sessionUrl0");
  const size_t colon = url.rfind(':');
  launched.rtsp_port = colon == std::string::npos ? 0 : uint16_t(atoi(url.c_str() + colon + 1));
  if (launched.rtsp_port == 0) launched.rtsp_port = 48010;
  auto address = find_address(host_, launched.rtsp_port);
  if (!address) return failed(address.error);
  launched.address = address.value;
  return launched;
}

Result<bool> Server::quit() {
  auto text = ask("/cancel", "", kTimeout, true);
  return text ? Result<bool>(true) : Result<bool>::failed(text.error);
}

}  // namespace hemu
