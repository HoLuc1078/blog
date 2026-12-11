# 樱羽小筑 · Petal Blog —— Rust 后端镜像（多阶段构建，目标平台 aarch64 / x86_64 通吃）
#
# 构建：  docker build -t petal-blog:latest .
# 运行：  docker run -d --name blog -p 8848:8848 -p 57773:57773 \
#           -v /var/blog:/app petal-blog:latest
#
# 数据（blog.db / uploads/ / templates/ / static/ / .secret_key）都在 /app 里，
# 由宿主机挂载进来，镜像本身不含任何用户数据。

# ---------- 构建阶段 ----------
FROM rust:1-bookworm AS build
WORKDIR /src

# 先把依赖单独编一遍缓存起来：只要 Cargo.toml / Cargo.lock 不变，改源码不会重编依赖
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && printf "fn main() {}" > src/main.rs \
 && cargo build --release \
 && rm -rf src

COPY src ./src
# 强制重编本期代码（上面那次 cargo build 产物是空壳）
RUN touch src/main.rs && cargo build --release

# ---------- 运行阶段 ----------
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=build /src/target/release/petal-blog /usr/local/bin/petal-blog

# 8848 = 公网（只读站点）；57773 = 管理端（写文章 / 草稿 / 管理 / 文件），别映射到公网
EXPOSE 8848 57773
ENV PORT=8848 \
    ADMIN_PORT=57773 \
    HOST=0.0.0.0 \
    ADMIN_HOST=0.0.0.0

CMD ["petal-blog"]