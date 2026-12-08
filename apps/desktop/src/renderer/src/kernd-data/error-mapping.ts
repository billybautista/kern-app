import {
  ConnectionLostError,
  NotConnectedError,
  RpcRequestError,
} from "client";
import { ErrorCode } from "protocol-ts";
import type { I18nKey } from "../i18n";

/**
 * Maps kernd client/RPC errors to safe i18n keys.
 * Never returns raw server error messages to the UI.
 */
export function mapKerndErrorToI18nKey(error: unknown): I18nKey {
  if (
    error instanceof NotConnectedError ||
    error instanceof ConnectionLostError
  ) {
    return "errors.notConnected";
  }

  if (error instanceof RpcRequestError) {
    switch (error.code) {
      case ErrorCode.NotFound:
        return "errors.notFound";
      case ErrorCode.AlreadyExists:
        return "errors.alreadyExists";
      case ErrorCode.InvalidPath:
        return "errors.invalidPath";
      case ErrorCode.InvalidParams:
        return "errors.invalidParams";
      case ErrorCode.InvalidState:
        return "errors.invalidState";
      case ErrorCode.ChatBusy:
        return "errors.chatBusy";
      case ErrorCode.WorkflowInvalid:
        return "errors.workflowInvalid";
      case ErrorCode.FeatureNotReady:
        return "errors.featureNotReady";
      case ErrorCode.BriefVersionStale:
        return "errors.briefStale";
      default:
        return "errors.generic";
    }
  }

  return "errors.generic";
}
