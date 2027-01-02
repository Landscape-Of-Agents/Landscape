const MODELS = Object.freeze({
  ChatGPT: ["gpt-4.1", "gpt-4.1-mini"],
  Claude: ["claude-sonnet-4-6", "claude-opus-4-6"],
  Grok: ["grok-4", "grok-3-mini"],
  Gemini: ["gemini-2.5-flash", "gemini-2.5-pro"],
  Ollama: [],
  Copilot: ["gpt-5", "claude-sonnet-4.6"]
});

const FIELDS = Object.freeze({
  ChatGPT: ["API key"],
  Claude: ["API key"],
  Grok: ["API key"],
  Gemini: ["API key"],
  Copilot: ["GitHub token with Copilot Requests permission"],
  Slack: ["Incoming webhook URL"],
  "Microsoft Teams": ["Workflow webhook URL"],
  WhatsApp: ["Access token", "Phone number ID", "Recipient with country code", "Graph API version"]
});

function validateConnection(name, values) {
  const fields = FIELDS[name];
  if (!fields || !Array.isArray(values) || values.length !== fields.length
    || values.some((value) => !String(value || "").trim())) {
    throw new Error("Fill in every connection field.");
  }
  if (name === "Slack" || name === "Microsoft Teams") {
    let url;
    try {
      url = new URL(values[0]);
    } catch {
      throw new Error("Enter an HTTPS webhook URL.");
    }
    if (url.protocol !== "https:" || !url.hostname || url.username || url.password) {
      throw new Error("Enter an HTTPS webhook URL.");
    }
  }
  if (name === "WhatsApp"
    && (!/^\d+$/.test(values[1]) || !/^\d+$/.test(values[2]) || !/^v\d+\.\d+$/.test(values[3]))) {
    throw new Error("Use numeric phone IDs and recipient, and a Graph API version such as v23.0.");
  }
}

async function post(url, headers, payload, signal) {
  let response;
  try {
    response = await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json", ...headers },
      body: JSON.stringify(payload),
      signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(100_000)]) : AbortSignal.timeout(100_000),
      redirect: "error"
    });
  } catch {
    throw new Error("Connection failed. Check your network and try again.");
  }
  if (!response.ok) {
    throw new Error(`Service returned HTTP ${response.status}. Check the connection, model, and account permissions.`);
  }
  if (response.status === 204 || !response.headers?.get?.("content-type")?.includes("application/json")) {
    return null;
  }
  try {
    return await response.json();
  } catch {
    throw new Error("The service returned an invalid response. Please try again.");
  }
}

async function discoverModels(service, key) {
  const endpoints = {
    ChatGPT: "https://api.openai.com/v1/models",
    Claude: "https://api.anthropic.com/v1/models",
    Ollama: "http://127.0.0.1:11434/api/tags"
  };
  if (!Object.hasOwn(endpoints,service)) throw new Error("Unsupported model directory.");
  const headers = service === "Claude" ? {"x-api-key":key,"anthropic-version":"2023-06-01"}
    : service === "ChatGPT" ? {Authorization:`Bearer ${key}`} : {};
  let response;
  try { response = await fetch(endpoints[service],{headers,redirect:"error",signal:AbortSignal.timeout(12000)}); }
  catch { throw new Error(service === "Ollama" ? "Start Ollama on this computer and install a local model." : "Could not reach the provider."); }
  if (!response.ok) throw new Error("Model access check failed (HTTP " + response.status + ").");
  const body = await response.json();
  const names = service === "Ollama" ? body.models?.filter(m => !m.remote_host && !/cloud/i.test(m.name)).map(m => m.name) :
    body.data?.map(m => m.id).filter(id => service === "Claude" ? id.startsWith("claude-") : /^gpt-/.test(id));
  const models = [...new Set((names || []).filter(name => typeof name === "string" && name.length <= 160))].slice(0,200);
  if (!models.length) throw new Error("No compatible models were found for this connection.");
  return models;
}

async function chat(account, provider, model, history, instructions, getCredentials, copilotDirectory, signal, catalog = MODELS, usage = () => {}) {
  const messages = history
    .filter((message) => message.role === "assistant" || message.role === "user")
    .map((message) => ({ role: message.role, content: message.body }));
  if (!catalog[provider]?.includes(model)) throw new Error("Choose a supported provider and model.");

  if (provider === "Ollama") {
    await getCredentials(account, provider);
    const prompt = instructions ? [{role:"system",content:instructions},...messages] : messages;
    const result = await post("http://127.0.0.1:11434/api/chat",{}, {model,messages:prompt,stream:false},signal);
    usage(result?.prompt_eval_count,result?.eval_count);
    return result?.message?.content || "";
  }
  if (provider === "Copilot") {
    const [token] = await getCredentials(account, provider);
    const executable = token ? await require("./copilot").ensureCopilot(copilotDirectory)
      : process.platform === "win32" ? "copilot.exe" : "copilot";
    const prompt = `${instructions || ""}\n${messages.map((message) => `${message.role}: ${message.content}`).join("\n")}`;
    const { execFile } = require("node:child_process");
    const { promisify } = require("node:util");
    const run = promisify(execFile);
    try {
      const result = await run(executable, [
        "--model", model, "-s", "--deny-tool", "*",
        "--no-custom-instructions", "-p", prompt
      ], {
        cwd: require("node:os").tmpdir(),
        timeout: 120_000,
        env: token ? {...process.env, COPILOT_GITHUB_TOKEN: token} : process.env,
        windowsHide: true,
        maxBuffer: 8 * 1024 * 1024
      });
      return result.stdout.trim();
    } catch (error) {
      if (error.code === "ENOENT") {
        throw new Error("Connect GitHub Copilot in Profile ? Integrations.");
      }
      throw new Error("Copilot could not complete the chat. Check CLI sign-in and model access.");
    }
  }

  const credentials = await getCredentials(account, provider);
  if (!credentials?.length) throw new Error(`Connect ${provider} in Profile → Integrations.`);
  const key = credentials[0];
  if (provider === "Claude") {
    const data = await post("https://api.anthropic.com/v1/messages", {
      "x-api-key": key,
      "anthropic-version": "2023-06-01"
    }, {
      model,
      messages,
      system: instructions || undefined,
      max_tokens: 4096
    }, signal);
    usage(data.usage?.input_tokens,data.usage?.output_tokens);
    return data.content.filter((block) => block.type === "text").map((block) => block.text).join("\n");
  }
  if (provider === "Gemini") {
    const data = await post(
      `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent`,
      { Authorization: `Bearer ${key}`, ...(credentials[1] ? { "x-goog-user-project": credentials[1] } : {}) },
      {
        contents: messages.map((message) => ({
          role: message.role === "assistant" ? "model" : "user",
          parts: [{ text: message.content }]
        })),
        ...(instructions ? { systemInstruction: { parts: [{ text: instructions }] } } : {})
      }, signal
    );
    usage(data.usageMetadata?.promptTokenCount,data.usageMetadata?.candidatesTokenCount);
    return data.candidates?.[0]?.content?.parts?.filter((part) => part.text)
      .map((part) => part.text).join("\n") || "";
  }
  const host = provider === "ChatGPT" ? "api.openai.com" : "api.x.ai";
  const prompt = instructions ? [{ role: "system", content: instructions }, ...messages] : messages;
  const data = await post(`https://${host}/v1/chat/completions`, {
    Authorization: `Bearer ${key}`
  }, { model, messages: prompt }, signal);
  usage(data.usage?.prompt_tokens,data.usage?.completion_tokens);
  return data.choices?.[0]?.message?.content || "";
}

async function share(account, channel, body, getCredentials) {
  const values = await getCredentials(account, channel);
  validateConnection(channel, values);
  if (channel === "Slack") {
    await post(values[0], {}, { text: body });
  } else if (channel === "Microsoft Teams") {
    const card = {
      type: "AdaptiveCard",
      version: "1.2",
      body: [{ type: "TextBlock", text: body, wrap: true }]
    };
    await post(values[0], {}, {
      type: "message",
      attachments: [{
        contentType: "application/vnd.microsoft.card.adaptive",
        content: card
      }]
    });
  } else if (channel === "WhatsApp") {
    const [token, phone, recipient, version] = values;
    await post(`https://graph.facebook.com/${version}/${phone}/messages`, {
      Authorization: `Bearer ${token}`
    }, {
      messaging_product: "whatsapp",
      to: recipient,
      type: "text",
      text: { body }
    });
  } else {
    throw new Error("Choose a supported messaging integration.");
  }
}

module.exports = { discoverModels, FIELDS, MODELS, chat, share, validateConnection };
