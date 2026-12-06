# syntax=docker/dockerfile:1
# Works with uv (pyproject.toml + uv.lock), plain requirements.txt, or a pip-installable pyproject.toml.
FROM python:3.13-slim

COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
ENV PYTHONUNBUFFERED=1 \
    PYTHONDONTWRITEBYTECODE=1 \
    UV_COMPILE_BYTECODE=1 \
    UV_LINK_MODE=copy \
    UV_PROJECT_ENVIRONMENT=/opt/venv \
    VIRTUAL_ENV=/opt/venv \
    PATH="/opt/venv/bin:$PATH"

WORKDIR /app

# Dependencies first so code changes don't reinstall them.
COPY pyproject.tom[l] uv.loc[k] requirements.tx[t] ./
RUN --mount=type=cache,target=/root/.cache/uv \
    if [ -f uv.lock ]; then uv sync --frozen --no-dev --no-install-project; \
    elif [ -f requirements.txt ]; then uv venv /opt/venv && uv pip install -r requirements.txt; \
    else uv venv /opt/venv; fi

COPY . .
RUN --mount=type=cache,target=/root/.cache/uv \
    if [ -f uv.lock ]; then uv sync --frozen --no-dev; \
    elif [ ! -f requirements.txt ] && [ -f pyproject.toml ]; then uv pip install .; fi

RUN useradd --system --uid 10001 app
USER app

EXPOSE __PORT__
# Change to your entrypoint, e.g. Django: ["gunicorn", "mysite.wsgi", "-b", "0.0.0.0:__PORT__"]
#                                 worker: ["python", "main.py"]
CMD ["sh", "-c", "exec uvicorn main:app --host 0.0.0.0 --port ${PORT:-__PORT__}"]
