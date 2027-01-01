/* Private, initial-only supervised Wing profile. Not a public launch ABI.
 * Encode/decode integers little-endian at the offsets below; no native struct
 * layout, pointer, executable path, descriptor, grant or scope is serialized. */
#ifndef DUNIT_WING_COHORT_PROTOCOL_H
#define DUNIT_WING_COHORT_PROTOCOL_H
#define WING_SUPERVISOR_FD 20
#define WING_UI_WEB_FD 21
#define WING_UI_NETWORK_FD 22
#define WING_CHILD_UI_FD 20
#define WING_CHILD_DATA_FD 21
#define WING_COHORT_PACKET_BYTES 40
#define WING_COHORT_MAGIC "WNGC"
#define WING_COHORT_VERSION 1
#define WING_COHORT_SELECT 1 /* UI->PID1, once */
#define WING_COHORT_STARTED 2 /* PID1->UI, after authenticated network ACK */
#define WING_COHORT_RETIRE 3 /* UI->PID1; zero all body fields */
#define WING_COHORT_RETIRED 4 /* PID1->UI; both auxiliary children actually reaped; UI must retire */
#define WING_COHORT_FAILED 5 /* PID1->UI; no valid connection */
/* Selected DWM-owned active cohort only. Same original exact IDs; no new
 * grant or child. Legacy RETIRE remains immediate cancellation (old direct
 * fixture does not admit these two opcodes). UI obtains both actual role
 * prepare replies before initiating graceful retirement. */
#define WING_COHORT_GRACEFUL_RETIRE 6 /* UI->PID1; exact selected IDs, all other fields zero */
#define WING_COHORT_GRACEFUL_READY 7 /* PID1->UI; exact selected IDs+actual STARTED PIDs, status/reserved zero */
#define WING_COHORT_GRACEFUL_DEADLINE_MS 15000
/* Default-off one-transition DWM build only; constants do not enable it.
 * Fields: new Web core, original Network core, then PID/status/reserved.
 * Requests have zero PID fields. Replies identify the actual retained
 * children indicated below; the Network PID and grant never change. */
#define WING_UI_REPLACEMENT_WEB_FD 23
#define WING_NETWORK_REPLACEMENT_WEB_FD 22
#define WING_COHORT_REPLACE_REQUEST 8 /* UI->PID1 */
#define WING_COHORT_REPLACE_STARTED 9 /* PID1->UI: new Web PID, original Network PID */
#define WING_COHORT_REPLACE_COMMITTED 10 /* UI->PID1: genuine main-frame commit */
#define WING_COHORT_REPLACE_OLD_REAPED 11 /* PID1->UI: old Web PID, original Network PID */
#define WING_COHORT_REPLACE_COMMIT_READY 12 /* PID1->UI: old Web PID, original Network PID */
#define WING_COHORT_REPLACE_DEADLINE_MS 60000
#define WING_COHORT_WEB_CORE_OFFSET 8
#define WING_COHORT_NET_CORE_OFFSET 16
#define WING_COHORT_WEB_PID_OFFSET 24
#define WING_COHORT_NET_PID_OFFSET 28
#define WING_COHORT_STATUS_OFFSET 32
#define WING_COHORT_RESERVED_OFFSET 36
#define WING_COHORT_STATUS_PROTOCOL 1
#define WING_COHORT_STATUS_SPAWN 2
#define WING_COHORT_STATUS_GRANT 3
#define WING_COHORT_STATUS_TIMEOUT 4
#define WING_COHORT_STATUS_MEMBER_EXIT 5
/* Existing kernel IPC, authenticated sender must equal actual Network child.
 * Magic/version/opcode/core ID; never contains grant or descriptor. */
#define WING_NETWORK_ACK_BYTES 16
#define WING_NETWORK_ACK_MAGIC "WNGN"
#define WING_NETWORK_ACK_OP 1
#endif
