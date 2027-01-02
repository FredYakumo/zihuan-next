import ipaddress
import json
import re
import socket
import ssl
import time
from base64 import b64encode
from contextlib import closing, suppress
from email.utils import parsedate_to_datetime
from html import unescape
from http.client import HTTPConnection
from urllib.parse import quote, unquote, urlsplit
from urllib.request import HTTPErrorProcessor, Request, build_opener, getproxies, proxy_bypass

PLUGIN_MANIFEST = {
    "plugin_type": "web_search_engine",
    "name": "parallel",
    "display_name": "Parallel（云端搜索，免密钥）",
    "description": "将搜索词发送至 Parallel 云端，匿名搜索有频率限制。单个网址由本机直接读取。",
    "version": "0.1.0",
    "config_fields": [],
}

ENDPOINT = "https://mcp.parallel.ai/mcp?tools=web_search"
USER_AGENT = "zihuan-next/" + PLUGIN_MANIFEST["version"]
VERSIONS = ("2025-11-25", "2025-06-18", "2025-03-26")
MAX_BYTES = 1024 * 1024
EVENT_END = re.compile(rb"\r?\n\r?\n|\r\r")


class _NoRedirect(HTTPErrorProcessor):
    def http_response(self, request, response):
        return response

    https_response = http_response


def _deadline(config):
    return time.monotonic() + float(config.get("timeout_secs") or 30)


def _remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError("请求超时")
    return seconds


def _chunks(response, deadline):
    remaining = MAX_BYTES
    while True:
        _remaining(deadline)
        chunk = response.read1(min(16384, remaining + 1))
        _remaining(deadline)
        if not chunk:
            return
        remaining -= len(chunk)
        if remaining < 0:
            raise RuntimeError("响应过大")
        yield chunk


def _messages(response, deadline):
    media = response.headers.get_content_type()
    chunks = _chunks(response, deadline)
    if media == "application/json":
        yield json.loads(b"".join(chunks))
    elif media == "text/event-stream":
        pending = bytearray()
        for chunk in chunks:
            start = max(0, len(pending) - 3)
            pending.extend(chunk)
            while boundary := EVENT_END.search(pending, start):
                event = pending[:boundary.start()]
                del pending[:boundary.end()]
                start = 0
                data = b"\n".join(line[5:].lstrip() for line in event.splitlines() if line.startswith(b"data:"))
                if data:
                    yield json.loads(data)


def _result(response, deadline, request_id):
    for message in _messages(response, deadline):
        if not isinstance(message, dict) or message.get("jsonrpc") != "2.0" or "method" in message:
            continue
        if type(message.get("id")) is not int or message["id"] != request_id:
            continue
        if "error" in message:
            raise RuntimeError("Parallel MCP 调用失败")
        result = message.get("result")
        if isinstance(result, dict):
            return result
        break
    raise RuntimeError("Parallel MCP 响应无效")


def _retry_hint(value):
    if value.isdecimal() and len(value) <= 10:
        return f"请在 {value} 秒后重试"
    with suppress(ValueError, TypeError, OverflowError):
        when = parsedate_to_datetime(value)
        return f"请在 {when.isoformat()} 后重试"
    return "请稍后重试"


def _search(query, deadline):
    opener = build_opener(_NoRedirect())
    headers = {
        "User-Agent": USER_AGENT,
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }

    def post(method, params, request_id=None):
        rpc = {"jsonrpc": "2.0", "method": method, "params": params}
        if request_id is not None:
            rpc["id"] = request_id
        request = Request(ENDPOINT, json.dumps(rpc).encode(), headers)
        with opener.open(request, timeout=_remaining(deadline)) as response:
            if response.status == 429:
                hint = _retry_hint(response.headers.get("Retry-After", ""))
                raise RuntimeError(f"Parallel 搜索达到频率限制，{hint}")
            if response.status != (202 if request_id is None else 200):
                raise RuntimeError(f"Parallel MCP 请求失败 (HTTP {response.status})")
            if method == "initialize":
                session = response.headers.get("Mcp-Session-Id")
                if session:
                    if not re.fullmatch(r"[!-~]+", session):
                        raise RuntimeError("Parallel MCP 会话无效")
                    headers["Mcp-Session-Id"] = session
            if request_id is not None:
                return _result(response, deadline, request_id)

    try:
        init = post("initialize", {
            "protocolVersion": VERSIONS[0],
            "capabilities": {},
            "clientInfo": {"name": "zihuan-next", "version": PLUGIN_MANIFEST["version"]},
        }, 1)
        version = init.get("protocolVersion")
        capabilities = init.get("capabilities")
        if version not in VERSIONS or not isinstance(capabilities, dict) or "tools" not in capabilities:
            raise RuntimeError("Parallel MCP 不支持所需协议或工具")
        headers["MCP-Protocol-Version"] = version
        post("notifications/initialized", {})
        result = post("tools/call", {
            "name": "web_search",
            "arguments": {
                "objective": f"查找与以下问题相关的网页和来源：{query}",
                "search_queries": [query[:200]],
            },
        }, 2)
        if result.get("isError"):
            raise RuntimeError("Parallel 搜索失败，请检查查询或稍后重试")
        return result
    finally:
        if "Mcp-Session-Id" in headers:
            with suppress(Exception):
                opener.open(Request(ENDPOINT, headers=headers, method="DELETE"), timeout=2).close()


def search(args: dict, config: dict) -> dict:
    query = (args.get("query") or "").strip()
    if not query:
        return {"results": []}
    if len(query) > 1000:
        raise ValueError("Parallel 搜索词不能超过 1000 个字符")
    result = _search(query, _deadline(config))
    return _format(result, args.get("search_count") or 3)


def _web_url(url):
    if not isinstance(url, str) or re.search(r"[\s\\\x00-\x1f\x7f]", url):
        raise ValueError("无效的网址")
    parsed = urlsplit(url)
    if parsed.scheme not in ("http", "https") or not parsed.hostname or parsed.username is not None:
        raise ValueError("仅支持不含凭据的 HTTP 或 HTTPS 网址")
    return parsed


def _format(result, count):
    payload = result.get("structuredContent")
    if payload is None:
        for block in result.get("content", []):
            if isinstance(block, dict) and block.get("type") == "text":
                payload = json.loads(block["text"])
                break
    if not isinstance(payload, dict) or not isinstance(payload.get("results"), list):
        raise RuntimeError("Parallel 搜索结果格式无效")
    results = []
    limit = max(1, min(10, int(count)))
    for item in payload["results"]:
        if not isinstance(item, dict):
            continue
        url = item.get("url")
        try:
            _web_url(url)
        except ValueError:
            continue
        excerpts = item.get("excerpts") or []
        title = item.get("title") or url
        if not isinstance(excerpts, list) or not isinstance(title, str) or len(url) > 4096:
            continue
        content = "\n".join(text for text in excerpts if isinstance(text, str))
        results.append(f"标题: {title[:500]}\n链接: {url}\n内容: {content[:4000]}")
        if len(results) == limit:
            break
    if payload["results"] and not results:
        raise RuntimeError("Parallel 未返回有效的搜索链接")
    return {"results": results}


def fetch_url_direct(args: dict, config: dict) -> dict:
    url = (args.get("url") or "").strip()
    parsed = _web_url(url)
    deadline = _deadline(config)
    host = parsed.hostname
    port = parsed.port or (443 if parsed.scheme == "https" else 80)
    addresses = [info[4][0] for info in socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)]
    for address in addresses:
        ip = ipaddress.ip_address(address)
        if not ip.is_global or ip.is_multicast or ip.is_reserved:
            raise ValueError("仅允许读取公网网页")
    address = addresses[0]
    headers = {"User-Agent": USER_AGENT, "Host": parsed.netloc}
    path = quote(parsed.path or "/", safe="/:@!$&'()*+,;=%")
    if parsed.query:
        path += "?" + quote(parsed.query, safe="/?:@!$&'()*+,;=%")
    target_host = f"[{address}]" if ":" in address else address
    proxy = None
    if not proxy_bypass(host):
        proxy_url = getproxies().get(parsed.scheme)
        if proxy_url:
            proxy = urlsplit(proxy_url if "://" in proxy_url else "http://" + proxy_url)
    if proxy is not None:
        if proxy.scheme != "http" or not proxy.hostname:
            raise ValueError("不支持该代理类型")
        proxy_headers = {}
        if proxy.username is not None:
            credentials = f"{unquote(proxy.username)}:{unquote(proxy.password or '')}"
            proxy_headers["Proxy-Authorization"] = "Basic " + b64encode(credentials.encode()).decode()
        with closing(HTTPConnection(proxy.hostname, proxy.port or 80, timeout=_remaining(deadline))) as connection:
            if parsed.scheme == "https":
                tunnel_headers = {"Host": f"{target_host}:{port}", **proxy_headers}
                connection.set_tunnel(address, port, headers=tunnel_headers)
                connection.connect()
                connection.sock = ssl.create_default_context().wrap_socket(connection.sock, server_hostname=host)
                connection.request("GET", path, headers=headers)
            else:
                headers.update(proxy_headers)
                connection.request("GET", f"http://{target_host}:{port}{path}", headers=headers)
            with connection.getresponse() as response:
                text = _page(response, deadline)
    else:
        with closing(HTTPConnection(address, port, timeout=_remaining(deadline))) as connection:
            connection.connect()
            if parsed.scheme == "https":
                connection.sock = ssl.create_default_context().wrap_socket(connection.sock, server_hostname=host)
            connection.request("GET", path, headers=headers)
            with connection.getresponse() as response:
                text = _page(response, deadline)
    return {"results": [f"链接: {url}\n内容: {text}"]}


def _page(response, deadline):
    if response.status != 200:
        raise RuntimeError(f"网页读取失败 (HTTP {response.status})")
    if response.headers.get_content_maintype() != "text":
        raise RuntimeError("仅支持读取文本网页")
    charset = response.headers.get_content_charset() or "utf-8"
    body = b"".join(_chunks(response, deadline)).decode(charset, "replace")
    return " ".join(unescape(re.sub(r"<[^<>]*>", " ", body)).split())
