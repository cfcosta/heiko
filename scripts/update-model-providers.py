#!/usr/bin/env python3
"""Refresh crates/heiko-ai-types/data/model-providers.json from models.dev.

The providers, their order and how each is reached are decided here. Their
models come from https://models.dev/api.json (MIT). A model that cannot call
tools or does not answer in text is left out: an agent can do nothing with it.

Usage: python3 scripts/update-model-providers.py [api.json]
"""

import datetime
import json
import pathlib
import re
import sys
import urllib.request

SOURCE = "https://models.dev/api.json"
ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "crates/heiko-ai-types/data/model-providers.json"

# id, name, wire format, address (None: as models.dev has it). `${NAME}` in an
# address is asked for next to the key.
PROVIDERS = [
    ("anthropic", "Anthropic", "messages", "https://api.anthropic.com/v1"),
    ("openai", "OpenAI", "responses", "https://api.openai.com/v1"),
    ("google", "Google", "chat", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("mistral", "Mistral", "chat", "https://api.mistral.ai/v1"),
    ("deepseek", "DeepSeek", "chat", None),
    ("groq", "Groq", "chat", "https://api.groq.com/openai/v1"),
    ("xai", "xAI", "chat", "https://api.x.ai/v1"),
    ("cohere", "Cohere", "chat", "https://api.cohere.ai/compatibility/v1"),
    ("moonshotai", "Moonshot AI", "chat", None),
    ("zai", "Z.AI", "chat", None),
    ("alibaba", "Alibaba", "chat", None),
    ("minimax", "MiniMax", "messages", None),
    ("cerebras", "Cerebras", "chat", "https://api.cerebras.ai/v1"),
    ("togetherai", "Together AI", "chat", "https://api.together.xyz/v1"),
    ("fireworks-ai", "Fireworks AI", "chat", None),
    ("deepinfra", "Deep Infra", "chat", "https://api.deepinfra.com/v1/openai"),
    ("huggingface", "Hugging Face", "chat", None),
    ("nvidia", "Nvidia", "chat", None),
    ("azure", "Azure", "responses", "https://${AZURE_RESOURCE_NAME}.openai.azure.com/openai/v1"),
    ("vercel", "Vercel AI Gateway", "chat", "https://ai-gateway.vercel.sh/v1"),
    ("cloudflare-workers-ai", "Cloudflare Workers AI", "chat", None),
    ("digitalocean", "DigitalOcean", "chat", None),
    ("siliconflow", "SiliconFlow", "chat", None),
    ("ollama-cloud", "Ollama Cloud", "chat", None),
    ("sambanova", "SambaNova", "chat", None),
    ("baseten", "Baseten", "chat", None),
    ("novita-ai", "Novita AI", "chat", None),
    ("nebius", "Nebius", "chat", None),
    ("venice", "Venice AI", "chat", "https://api.venice.ai/api/v1"),
    ("poe", "Poe", "chat", None),
    ("chutes", "Chutes", "chat", None),
    ("scaleway", "Scaleway", "chat", None),
    ("ovhcloud", "OVHcloud", "chat", None),
    ("hetzner", "Hetzner", "chat", None),
    ("xiaomi", "Xiaomi", "chat", None),
    ("stepfun-ai", "StepFun", "chat", None),
    ("inception", "Inception", "chat", None),
    ("vultr", "Vultr", "chat", None),
    ("wandb", "CoreWeave", "chat", None),
    ("crusoe", "Crusoe", "chat", None),
    ("gmicloud", "GMI Cloud", "chat", None),
    ("nearai", "NEAR AI", "chat", None),
    ("arcee", "Arcee", "chat", None),
    ("friendli", "Friendli", "chat", None),
    ("infomaniak", "Infomaniak", "chat", None),
]

LABELS = {
    "AZURE_RESOURCE_NAME": "Resource name",
    "CLOUDFLARE_ACCOUNT_ID": "Account ID",
    "INFOMANIAK_PRODUCT_ID": "Product ID",
}


def model(raw):
    options = raw.get("reasoning_options") or []
    efforts = next(
        (o.get("values", []) for o in options if o["type"] == "effort"), []
    )
    limit, cost = raw.get("limit", {}), raw.get("cost") or {}
    out = {
        "id": raw["id"],
        "name": raw.get("name") or raw["id"],
        "context": limit.get("context") or 128_000,
        "output": limit.get("output") or 8_192,
        "released": raw.get("release_date") or "",
        "cost": [
            cost.get(k) or 0
            for k in ("input", "output", "cache_read", "cache_write")
        ],
    }
    if raw.get("reasoning"):
        out["reasoning"] = True
    if [e for e in efforts if e]:
        out["efforts"] = [e for e in efforts if e]
    if any(o["type"] == "budget_tokens" for o in options) and not efforts:
        out["budget"] = True
    if "image" in raw.get("modalities", {}).get("input", []):
        out["images"] = True
    if raw.get("structured_output"):
        out["schema"] = True
    field = raw.get("interleaved")
    if isinstance(field, dict) and field.get("field"):
        out["thinking_field"] = field["field"]
    return out


# Models that speak, translate, moderate or research instead of working with
# an agent's tools, and agents sold as models.
OTHER_JOBS = re.compile(
    r"safeguard|guard|-live|deep-research|translate|claude-code|multi-agent|omni"
    r"|healthcare|legal|abliterated|-audio|voxtral|ocr"
)

# The model for each kind of job: families in order of preference, the
# newest version of the first family a provider has.
FAMILIES = {
    "deep": [
        r"claude-opus-V", r"gpt-V-astra", r"gpt-5-[56]", r"gemini-V-carbon",
        r"gemini-V-pro(-preview)?", r"grok-V", r"kimi-kV-pro", r"glm-V",
        r"deepseek-vV-pro", r"mistral-large-(V|latest)", r"qwenV-max",
        r"minimax-mV", r"step-V", r"command-a-plus.*", r"mimo-vV-pro",
        r"kimi-kV", r"nemotron-V-ultra.*", r"qwen-?V-27b", r"gpt-oss-120b", r"mercury-V",
    ],
    "balanced": [
        r"claude-sonnet-V", r"gpt-V-sol", r"gemini-V-neon", r"grok-V",
        r"kimi-kV-flash", r"qwenV-max", r"minimax-mV-flash",
        r"(deepseek-vV-flash(-\d+)?|deepseek-flash)", r"mistral-5-flash",
        r"glm-V-flash", r"nemotron-V-super.*", r"inkling-2-small",
        r"command-a-reasoning.*", r"mercury-V", r"step-V-flash",
    ],
    "fast": [
        r"claude-haiku-V", r"gpt-V-luna", r"gemini-V-flash-lite(-preview)?",
        r"(deepseek-vV-flash(-\d+)?|deepseek-flash)", r"glm-V-flash",
        r"mistral-5-nano", r"qwenV-(flash|35b-a3b)", r"minimax-mV-flash",
        r"kimi-kV-flash", r"mimo-vV-flash", r"step-V-flash",
        r"nemotron-V-lightning.*", r"gpt-oss-20b", r"gemma-4-.*",
        r"north-mini-code.*", r"mercury-V",
    ],
}


def family(model_id):
    """`deepseek-ai/DeepSeek-V4.1-Flash-1214` as `deepseek-v4-1-flash-1214`."""
    name = re.split(r"[/]", model_id.lower())[-1]
    name = re.sub(r"(?<=\d)p(?=\d)", "-", name)  # Fireworks: `glm-5p4`
    name = re.sub(r"[.:_]", "-", name)
    return re.sub(r"^(anthropic|openai|google|zai|nvidia)-(?=\w)", "", name)


def offered(raw):
    return (
        raw.get("tool_call")
        and "text" in raw.get("modalities", {}).get("output", [])
        and raw.get("status") != "deprecated"
        and not OTHER_JOBS.search(raw["id"].lower())
    )


# Mistral also sells other makers' models. Its own are why one goes there.
OWN = {"mistral": re.compile(r"mistral|ministral")}


def tiers(provider, models):
    if provider in OWN:
        models = [m for m in models if OWN[provider].match(m["id"])]
    picks, taken = {}, set()
    for tier, families in FAMILIES.items():
        for pattern in families:
            # Two digits at most, or a date would be the newest version.
            version = r"(?P<v>\d{1,2}(?:-\d{1,2})?)"
            rule = re.compile(pattern.replace("V", version, 1))
            found = []
            for m in models:
                match = rule.fullmatch(family(m["id"]))
                if match and m["id"] not in taken:
                    v = match.groupdict().get("v") or "0"
                    v = [int(n) for n in v.split("-")]
                    found.append((v, m["released"], m["id"], m))
            if found:
                best = max(found)[-1]
                picks[tier] = best["id"]
                taken.add(best["id"])
                break
    return picks


def main():
    if len(sys.argv) > 1:
        raw = json.loads(pathlib.Path(sys.argv[1]).read_text())
    else:
        with urllib.request.urlopen(SOURCE) as reply:
            raw = json.load(reply)
    today = datetime.datetime.now(datetime.timezone.utc).date()
    providers = []
    for key, name, wire, url in PROVIDERS:
        source = raw[key]
        url = (url or source["api"]).rstrip("/")
        models = sorted(
            (model(m) for m in source["models"].values() if offered(m)),
            key=lambda m: m["id"],
        )
        if key == "azure":
            # The address serves OpenAI's own models in this format.
            models = [m for m in models if m["id"].startswith(("gpt-", "o"))]
        env = source.get("env", [])
        fields = [v for v in env if "${" + v + "}" in url]
        secrets = [v for v in env if v not in fields]
        assert models and secrets, key
        picks = tiers(key, models)
        for m in models:
            m["tier"] = next((t for t, i in picks.items() if i == m["id"]), None)
            if m["tier"] is None:
                del m["tier"]
            del m["released"]
        providers.append(
            {
                "id": key,
                "name": name,
                "wire": wire,
                "url": url,
                "keys": source.get("doc", ""),
                "env": secrets,
                "fields": [{"name": f, "label": LABELS[f]} for f in fields],
                "models": models,
            }
        )
        print(f"{name:24}{len(models):4}  {picks}", file=sys.stderr)
    lines = ",\n".join(json.dumps(p, ensure_ascii=False) for p in providers)
    OUT.write_text(
        f'{{"source": "{SOURCE}", "fetched": "{today}", "providers": [\n{lines}\n]}}\n'
    )


if __name__ == "__main__":
    main()
