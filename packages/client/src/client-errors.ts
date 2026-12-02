export class RpcRequestError extends Error {
  readonly code: number;
  readonly data: unknown;

  constructor(code: number, message: string, data?: unknown) {
    super(message);
    this.name = "RpcRequestError";
    this.code = code;
    this.data = data;
  }
}

export class NotConnectedError extends Error {
  constructor() {
    super("Not connected to kernd");
    this.name = "NotConnectedError";
  }
}

export class ConnectionLostError extends Error {
  constructor() {
    super("Connection to kernd was lost");
    this.name = "ConnectionLostError";
  }
}

export class RequestTimeoutError extends Error {
  constructor() {
    super("Request timed out");
    this.name = "RequestTimeoutError";
  }
}

export class ProtocolMismatchError extends Error {
  constructor() {
    super("Protocol version mismatch with kernd");
    this.name = "ProtocolMismatchError";
  }
}
