package com.mcje.converter;

import java.io.IOException;
import java.util.concurrent.TimeUnit;

import okhttp3.HttpUrl;
import okhttp3.MediaType;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.RequestBody;
import okhttp3.Response;
import okhttp3.ResponseBody;

/**
 * 统一 HTTP 客户端。只访问 Modrinth / Fabric Meta 等公开 API。
 */
public final class Http {

    public static final String UA = "MCJE-ModConverter-Android/1.0";
    private static final MediaType JSON = MediaType.get("application/json; charset=utf-8");

    private static volatile OkHttpClient client;

    private Http() {
    }

    public static OkHttpClient client() {
        if (client == null) {
            synchronized (Http.class) {
                if (client == null) {
                    client = new OkHttpClient.Builder()
                            .connectTimeout(10, TimeUnit.SECONDS)
                            .readTimeout(25, TimeUnit.SECONDS)
                            .callTimeout(45, TimeUnit.SECONDS)
                            .retryOnConnectionFailure(true)
                            .build();
                }
            }
        }
        return client;
    }

    /** 临时性网络错误（断网 / 超时 / 429 / 5xx）。 */
    public static final class TransientException extends Exception {
        public TransientException(String message) {
            super(message);
        }
    }

    public static String get(HttpUrl url) throws TransientException {
        Request request = new Request.Builder().url(url).header("User-Agent", UA).get().build();
        return execute(request);
    }

    public static String get(String url) throws TransientException {
        Request request = new Request.Builder().url(url).header("User-Agent", UA).get().build();
        return execute(request);
    }

    public static String postJson(String url, String json) throws TransientException {
        Request request = new Request.Builder()
                .url(url)
                .header("User-Agent", UA)
                .post(RequestBody.create(json, JSON))
                .build();
        return execute(request);
    }

    private static String execute(Request request) throws TransientException {
        try (Response response = client().newCall(request).execute()) {
            if (!response.isSuccessful()) {
                int code = response.code();
                if (code == 429 || code >= 500) {
                    throw new TransientException("HTTP " + code + "（限流或服务端错误）");
                }
                throw new TransientException("HTTP " + code);
            }
            ResponseBody body = response.body();
            return body == null ? "" : body.string();
        } catch (IOException e) {
            String reason = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
            throw new TransientException(reason);
        }
    }
}
