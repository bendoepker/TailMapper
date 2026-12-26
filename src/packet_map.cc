#include <windows.h>
#include "packet_map.hh"
#include "windivert.h"

void pm_handle_message(Global *g, MSG msg);
void pm_process_packets(Global *g);
void pm_recalc_filters(Global *g);
void pm_shutdown(Global *g);
void pm_create_filter(Global *g);
void pm_process_remaining_packets(Global *g);
void pm_process_single_packet(Global *g);
void pm_send_packet(Global *g);

/*
 *  What to do with a captured packet after translation
 */
enum PMAction {
    PM_PASS,            /* not ours, reinject it untouched */
    PM_SEND,            /* translated, checksums already patched */
    PM_SEND_RECALC,     /* translated, checksums need a full recompute (offloaded / absent) */
    PM_DROP,            /* can not be translated, drop it */
};

constexpr u8 PROTO_ICMP = 1;
constexpr u8 PROTO_TCP = 6;
constexpr u8 PROTO_UDP = 17;
constexpr u8 PROTO_ICMPV6 = 58;

constexpr u8 ICMP_ECHO_REPLY = 0;
constexpr u8 ICMP_ECHO_REQUEST = 8;
constexpr u8 ICMPV6_ECHO_REQUEST = 128;
constexpr u8 ICMPV6_ECHO_REPLY = 129;

PMAction pm_translate_inbound(Global *g);
PMAction pm_translate_outbound(Global *g);
WINDIVERT_IPHDR *pm_calc_ipv4_header_pos(WINDIVERT_IPV6HDR *ipv6);
WINDIVERT_IPV6HDR *pm_calc_ipv6_header_pos(WINDIVERT_IPHDR *ipv4);

DWORD __stdcall PM::thread(void *_g) {
    /* This is the thread that is responsible for actually
     * doing the packet mapping work. There should be absolutely
     * no unnecessary work done, and all work needs to be fast */
    TRACE("%s", "Packet mapping thread started");
    Global *g = (Global*)_g;
    if(!g)
        return 1;

    MSG msg;
    /* force message queue creation */
    PeekMessage(&msg, 0, 0, 0, PM_NOREMOVE);

    /* wait for tailscale to report our own addresses, but don't block shutdown */
    {
        HANDLE startup_events[] = { g->shutdown_event, g->host_addrs_ready };
        auto res = WaitForMultipleObjects(2, startup_events, 0, INFINITE);
        if(res != WAIT_OBJECT_0 + 1) {
            free(g->pm.pbuf);
            g->pm.pbuf = 0;
            return 0;
        }
    }

    PostMessage(g->main_window, WM_TM_PM_THREAD_READY, 0, 0);

#define SHUTDOWN_EVENT_IDX 0
#define MESSAGE_EVENT_IDX 1
#define ROV_EVENT_IDX 2
    for(;;) {
        HANDLE events[] = {
            g->shutdown_event,      /* SHUTDOWN_EVENT_IDX */
            g->pm.message_ready,    /* MESSAGE_EVENT_IDX */
            g->pm.rov.hEvent,       /* ROV_EVENT_IDX */
        };
        constexpr DWORD nevents = sizeof(events) / sizeof(*events);

        auto res = WaitForMultipleObjects(nevents, events, 0, INFINITE);
        if(res >= WAIT_OBJECT_0 + nevents) {
            ERR("Packet mapping thread wait failed: %lu", GetLastError());
            pm_shutdown(g);
            free(g->pm.pbuf);
            g->pm.pbuf = 0;
            return 1;
        }

        switch(res - WAIT_OBJECT_0) {
            case SHUTDOWN_EVENT_IDX:
                pm_shutdown(g);
                free(g->pm.pbuf);
                g->pm.pbuf = 0;
                return 0;
            case MESSAGE_EVENT_IDX:
                /* reset before draining so a message posted mid-drain re-signals it */
                ResetEvent(g->pm.message_ready);
                while(PeekMessage(&msg, 0, 0, 0, PM_REMOVE)) {
                    pm_handle_message(g, msg);
                }
                break;
            case ROV_EVENT_IDX:
                pm_process_packets(g);
                break;
        }
    }
#undef SHUTDOWN_EVENT_IDX
#undef MESSAGE_EVENT_IDX
#undef ROV_EVENT_IDX
}

void pm_handle_message(Global *g, MSG msg) {
    auto& pm = g->pm;
    switch(msg.message) {
        case WM_TM_ENABLE_MAP: /* Deprecated */
        case WM_TM_DISABLE_MAP: /* Deprecated */
        case WM_TM_RECALC_FILTERS:
            pm_recalc_filters(g);
            return;
    }
}

void pm_recalc_filters(Global *g) {
    /* Map to min/max ip range and add to filter */
    /* Reopen windivert handle when not processing packets */
    if(g->pm.wd_handle)
        pm_shutdown(g);

    /* create a new filter for the new route */
    auto ibf = g->rmap.get_inbound_filter();
    auto obf = g->rmap.get_outbound_filter();
    vector<string> parts {};
    if(!ibf.empty())
        parts.push_back("(inbound and (" + ibf + "))");
    if(!obf.empty())
        parts.push_back("(outbound and (" + obf + "))");
    if(parts.empty()) {
        g->pm.filter.clear();
        PRINT("%s", "WinDivert filter cleared, no active mappings");
        return;
    }
    g->pm.filter = join_strs(" or ", parts);
    PRINT("WinDivert filter updated: %s", g->pm.filter.c_str());

    /* Validate the filter first so a bad filter gives a useful message */
    const char *filter_err = 0;
    UINT filter_err_pos = 0;
    if(!WinDivertHelperCompileFilter(g->pm.filter.c_str(), WINDIVERT_LAYER_NETWORK,
                0, 0, &filter_err, &filter_err_pos)) {
        ERR("Invalid WinDivert filter (%s) at position %u", filter_err ? filter_err : "unknown", filter_err_pos);
        return;
    }

    /* Open a new handle with the new mappings */
    HANDLE h = WinDivertOpen(g->pm.filter.c_str(), WINDIVERT_LAYER_NETWORK, 0, 0);
    if(h == INVALID_HANDLE_VALUE) {
        /* ERROR_ACCESS_DENIED -> not elevated, ERROR_FILE_NOT_FOUND -> driver files missing */
        ERR("WinDivertOpen failed: %lu", GetLastError());
        g->pm.wd_handle = 0;
        return;
    }

    g->pm.wd_handle = h;
    g->pm.recv_pending = false;

    /* Initiate the recv loop */
    pm_process_packets(g);
}

static bool pm_recv(Global *g) {
    /*
     *  Start a receive into g->pm.opbuf. Returns true when a packet completed
     *  synchronously and is ready to process. Returns false when the receive is
     *  pending (g->pm.recv_pending is set) or the handle can not receive anymore.
     */
    auto& pm = g->pm;
    for(;;) {
        ResetEvent(pm.rov.hEvent);
        pm.addr_len = sizeof(pm.addr);
        if(WinDivertRecvEx(pm.wd_handle, pm.opbuf, MAX_PACKET_SIZE, 0,
                    0, &pm.addr, &pm.addr_len, &pm.rov)) {
            /* the byte count is only reliable through the overlapped result */
            DWORD n = 0;
            GetOverlappedResult(pm.wd_handle, &pm.rov, &n, 0);
            pm.packet_len = n;
            return true;
        }

        auto err = GetLastError();
        switch(err) {
            case ERROR_IO_PENDING:
                pm.recv_pending = true;
                return false;
            case ERROR_INSUFFICIENT_BUFFER:
                /* oversized packet was dropped by windivert, grab the next one */
                continue;
            case ERROR_NO_DATA:
                /* handle has been shutdown and the queue is empty */
                return false;
            default:
                ERR("WinDivertRecvEx failed: %lu", err);
                return false;
        }
    }
}

void pm_process_packets(Global *g) {
    /*
     *  This is a state machine implementation
     *
     *  State Diagram:
     *
     *        [new ctx] -> pm_recv() ─pending→ [main control function]
     *                      |    ↑                        │
     *                    sync   │                        │
     *                      ↓    │                   rov signaled
     *      pm_process_single_packet()                    │
     *                      ↑                             │
     *                      └─────────────────────────────┘
     *
     */
    auto& pm = g->pm;
    if(!pm.wd_handle) {
        /* stale signal from a handle that has since been closed */
        ResetEvent(pm.rov.hEvent);
        pm.recv_pending = false;
        return;
    }

    pm.working = true;

    if(pm.recv_pending) {
        DWORD n = 0;
        if(GetOverlappedResult(pm.wd_handle, &pm.rov, &n, 0)) {
            pm.recv_pending = false;
            pm.packet_len = n;
            pm_process_single_packet(g);
        } else {
            auto err = GetLastError();
            if(err == ERROR_IO_INCOMPLETE) {
                /* spurious wake, the receive is still in flight */
                pm.working = false;
                return;
            }
            pm.recv_pending = false;
            if(err == ERROR_NO_DATA) {
                pm.working = false;
                return;
            }
            ERR("Overlapped receive failed: %lu", err);
            /* fall through and try a fresh receive */
        }
    }

    while(pm_recv(g)) {
        pm_process_single_packet(g);
    }

    pm.working = false;
}

void pm_process_remaining_packets(Global *g) {
    /*
     *  g->pm.wd_handle is guaranteed to be open here, but receiving is shutdown,
     *  so no new packets will be queued. Consume whatever is already queued so
     *  those packets are not lost, then return.
     */
    auto& pm = g->pm;
    pm.working = true;

    if(pm.recv_pending) {
        /*
         *  A pending receive means the queue was empty when it was issued, cancel it.
         *  If a packet landed in the meantime the result still comes back as success.
         */
        CancelIoEx(pm.wd_handle, &pm.rov);
        DWORD n = 0;
        if(GetOverlappedResult(pm.wd_handle, &pm.rov, &n, 1)) {
            pm.packet_len = n;
            pm_process_single_packet(g);
        }
        pm.recv_pending = false;
    }

    /* pm_recv() returns false on ERROR_NO_DATA once the queue is empty */
    while(pm_recv(g)) {
        pm_process_single_packet(g);
    }
    if(pm.recv_pending) {
        /* shouldn't happen after a recv shutdown, but never leave an i/o in flight */
        CancelIoEx(pm.wd_handle, &pm.rov);
        DWORD n = 0;
        GetOverlappedResult(pm.wd_handle, &pm.rov, &n, 1);
        pm.recv_pending = false;
    }

    pm.working = false;
}

void pm_shutdown(Global *g) {
    if(g->pm.wd_handle) {
        WinDivertShutdown(g->pm.wd_handle, WINDIVERT_SHUTDOWN_RECV);
        pm_process_remaining_packets(g);
        WinDivertShutdown(g->pm.wd_handle, WINDIVERT_SHUTDOWN_SEND);
        WinDivertClose(g->pm.wd_handle);
        g->pm.wd_handle = 0;
    }
    g->pm.recv_pending = false;
    ResetEvent(g->pm.rov.hEvent);
}

void pm_process_single_packet(Global *g) {
    /*
     *  g->pm.opbuf
     *       .packet_len
     *       .addr
     *       .addr_len
     *  are filled with a captured packet
     *
     *  The translators move g->pm.spbuf / g->pm.spbufsz to the rewritten packet.
     *  If a translator passes on a packet it is reinjected untouched.
     */
    auto& pm = g->pm;
    pm.spbuf = pm.opbuf;
    pm.spbufsz = pm.packet_len;

    auto action = pm.addr.Outbound ? pm_translate_outbound(g) : pm_translate_inbound(g);
    switch(action) {
        case PM_DROP:
            return;
        case PM_SEND_RECALC:
            /* full pass over the packet, only when the original checksum couldn't be trusted */
            WinDivertHelperCalcChecksums(pm.spbuf, pm.spbufsz, &pm.addr, 0);
            break;
        case PM_PASS:
        case PM_SEND:
            break;
    }

    /* Send and wait for the operation to complete */
    ResetEvent(pm.sov.hEvent);
    auto res = WinDivertSendEx(pm.wd_handle, pm.spbuf, pm.spbufsz, 0,
            0, &pm.addr, pm.addr_len, &pm.sov);
    if(res)
        return;

    DWORD err = GetLastError();
    if(err != ERROR_IO_PENDING) {
        TRACE("WinDivertSendEx failed: %lu", err);
        return;
    }

    DWORD bytes_sent = 0;
    GetOverlappedResult(pm.wd_handle, &pm.sov, &bytes_sent, 1);
}

/*
 *
 *  Checksum helpers
 *
 *  Words are summed straight out of memory without byte swapping, one's complement
 *  addition is byte order independent so the result lands in network order as is.
 *  Only the words that change are ever summed, the payload is never re-read.
 *
 */
static ALWAYS_INLINE u32 cs_sum(u32 sum, const void *p, u32 nwords) {
    auto w = (const u16*)p;
    for(u32 i = 0; i < nwords; i++)
        sum += w[i];
    return sum;
}

static ALWAYS_INLINE u16 cs_fold(u32 sum) {
    sum = (sum & 0xffff) + (sum >> 16);
    sum = (sum & 0xffff) + (sum >> 16);
    return (u16)sum;
}

/* RFC 1624 eqn. 3: HC' = ~(~HC + ~m + m'), m = words removed, m' = words added */
static ALWAYS_INLINE u16 cs_update(u16 cksum, u32 removed, u32 added) {
    u32 sum = (u32)(u16)~cksum + (u32)(u16)~cs_fold(removed) + (u32)cs_fold(added);
    return (u16)~cs_fold(sum);
}

static ALWAYS_INLINE void cs_ipv4_header(WINDIVERT_IPHDR *ipv4) {
    /* only ever called on a 20 byte header that we wrote */
    ipv4->Checksum = 0;
    ipv4->Checksum = (u16)~cs_fold(cs_sum(0, ipv4, 10));
}

static void pm_clamp_mss(WINDIVERT_TCPHDR *tcp, u32 tcp_len, u32 *removed, u32 *added) {
    /*
     *  Translated packets grow by 20 bytes and the tailnet MTU is 1280, so clamp
     *  the MSS on SYNs in both directions. Edited in place, the changed words are
     *  added to *removed / *added so the checksum update stays incremental.
     */
    if(!tcp->Syn)
        return;
    u32 hl = tcp->HdrLength * 4;
    if(hl <= 20 || hl > tcp_len)
        return;

    u8 *opt = (u8*)tcp;
    for(u32 i = 20; i < hl;) {
        u8 kind = opt[i];
        if(kind == 0)       /* end of options */
            return;
        if(kind == 1) {     /* nop */
            i++;
            continue;
        }
        if(i + 1 >= hl)
            return;
        u8 len = opt[i + 1];
        if(len < 2 || i + len > hl)
            return;
        if(kind == 2 && len == 4) {
            u16 old_raw;
            memcpy(&old_raw, opt + i + 2, 2);
            if(_byteswap_ushort(old_raw) <= TS_MAX_MSS)
                return;
            u16 new_raw = _byteswap_ushort((u16)TS_MAX_MSS);
            memcpy(opt + i + 2, &new_raw, 2);
            /* a word at an odd offset lands byte swapped in the checksum */
            bool odd = (i + 2) & 1;
            *removed += odd ? _byteswap_ushort(old_raw) : old_raw;
            *added += odd ? _byteswap_ushort(new_raw) : new_raw;
            return;
        }
        i += len;
    }
}

PMAction pm_translate_outbound(Global *g) {
    /*
     *  IPv4 -> IPv6, in place
     *
     *  [  headroom  ][ IPv4 hdr ][ payload ...
     *  ^pbuf         ^opbuf      ^payload (never moves)
     *        [   IPv6 hdr (40)   ][ payload ...
     *        ^spbuf = payload - 40
     *
     *  The IPv6 header overlaps the old IPv4 header, so everything needed from
     *  the IPv4 header is copied into locals before anything is written.
     */
    auto& pm = g->pm;
    if(pm.packet_len < 20)
        return PM_DROP;
    auto ipv4 = (WINDIVERT_IPHDR*)pm.opbuf;
    if(ipv4->Version != 4)
        return PM_PASS;

    u32 ihl = ipv4->HdrLength * 4;
    u32 total = _byteswap_ushort(ipv4->Length);
    if(ihl < 20 || total < ihl || total > pm.packet_len)
        return PM_DROP;

    if(WINDIVERT_IPHDR_GET_MF(ipv4) || WINDIVERT_IPHDR_GET_FRAGOFF(ipv4) != 0) {
        /* TODO: IPv6 needs a fragment extension header for these */
        TRACE("%s", "Dropping fragmented IPv4 packet");
        return PM_DROP;
    }

    u8 tos = ipv4->TOS;
    u8 ttl = ipv4->TTL;
    u8 proto = ipv4->Protocol;
    u32 src4 = ipv4->SrcAddr;
    u32 dst4 = ipv4->DstAddr;
    u32 plen = total - ihl;
    u8 *payload = pm.opbuf + ihl;

    /* validate before anything is written so PM_PASS / PM_DROP leave the packet intact */
    bool cs_valid;
    switch(proto) {
        case PROTO_TCP:
            if(plen < 20)
                return PM_DROP;
            cs_valid = pm.addr.TCPChecksum;
            break;
        case PROTO_UDP:
            if(plen < 8)
                return PM_DROP;
            /* a zero UDP checksum means "none" in IPv4 but is mandatory in IPv6 */
            cs_valid = pm.addr.UDPChecksum && ((WINDIVERT_UDPHDR*)payload)->Checksum != 0;
            break;
        case PROTO_ICMP:
            if(plen < 8)
                return PM_DROP;
            /* TODO: error messages carry an inner packet that needs translating too */
            if(payload[0] != ICMP_ECHO_REQUEST && payload[0] != ICMP_ECHO_REPLY)
                return PM_DROP;
            cs_valid = true;    /* ICMP is never checksum offloaded */
            break;
        default:
            return PM_DROP;
    }

    auto ipv6 = pm_calc_ipv6_header_pos(ipv4);

    /* writes the 4via6 destination straight into the header, only on a match */
    if(!g->rmap.map_outbound(dst4, src4, pm.addr.Network.IfIdx, pm.addr.Network.SubIfIdx,
                (u8*)ipv6->DstAddr))
        return PM_PASS;

    /* version 6 | traffic class | flow label 0 */
    *(u32*)ipv6 = _byteswap_ulong(0x60000000u | ((u32)tos << 20));
    ipv6->Length = _byteswap_ushort((u16)plen);
    ipv6->NextHdr = proto == PROTO_ICMP ? PROTO_ICMPV6 : proto;
    ipv6->HopLimit = ttl;
    memcpy(ipv6->SrcAddr, g->host_addr_ipv6, 16);

    pm.spbuf = (BYTE*)ipv6;
    pm.spbufsz = plen + 40;
    pm.addr.IPv6 = 1;

    u32 removed = cs_sum(cs_sum(0, &src4, 2), &dst4, 2);
    u32 added = cs_sum(0, ipv6->SrcAddr, 16);   /* src + dst, contiguous */

    switch(proto) {
        case PROTO_TCP: {
            auto tcp = (WINDIVERT_TCPHDR*)payload;
            pm_clamp_mss(tcp, plen, &removed, &added);
            if(!cs_valid)
                return PM_SEND_RECALC;
            tcp->Checksum = cs_update(tcp->Checksum, removed, added);
            pm.addr.TCPChecksum = 1;
            return PM_SEND;
        }
        case PROTO_UDP: {
            if(!cs_valid)
                return PM_SEND_RECALC;
            auto udp = (WINDIVERT_UDPHDR*)payload;
            udp->Checksum = cs_update(udp->Checksum, removed, added);
            if(udp->Checksum == 0)
                udp->Checksum = 0xffff;
            pm.addr.UDPChecksum = 1;
            return PM_SEND;
        }
        case PROTO_ICMP: {
            /* ICMPv4 has no pseudo header, ICMPv6 does: start from nothing removed */
            auto icmp = (WINDIVERT_ICMPV6HDR*)payload;
            removed = *(u16*)payload;   /* type | code */
            icmp->Type = icmp->Type == ICMP_ECHO_REQUEST ? ICMPV6_ECHO_REQUEST : ICMPV6_ECHO_REPLY;
            added += *(u16*)payload;
            added += _byteswap_ushort((u16)plen);       /* upper layer length */
            added += _byteswap_ushort((u16)PROTO_ICMPV6);
            icmp->Checksum = cs_update(icmp->Checksum, removed, added);
            return PM_SEND;
        }
    }
    return PM_DROP;
}

PMAction pm_translate_inbound(Global *g) {
    /*
     *  IPv6 -> IPv4, in place
     *
     *  [  headroom  ][     IPv6 hdr (40)    ][ payload ...
     *  ^pbuf         ^opbuf                  ^payload (never moves)
     *                          [ IPv4 (20) ][ payload ...
     *                          ^spbuf = payload - 20
     *
     *  The IPv4 header overlaps the end of the IPv6 header (the addresses), so
     *  those are summed / copied before the IPv4 header is written.
     */
    auto& pm = g->pm;
    if(pm.packet_len < 40)
        return PM_PASS;
    auto ipv6 = (WINDIVERT_IPV6HDR*)pm.opbuf;
    if(ipv6->Version != 6)
        return PM_PASS;

    u32 plen = _byteswap_ushort(ipv6->Length);
    if(40 + plen > pm.packet_len || 20 + plen > 0xffff)
        return PM_DROP;

    u8 proto = ipv6->NextHdr;
    u8 *payload = pm.opbuf + 40;

    u32 dst4, ifidx, subifidx;
    if(!g->rmap.map_inbound((u8*)ipv6->SrcAddr, &dst4, &ifidx, &subifidx))
        return PM_PASS;     /* not ours, or nothing local has talked on this route yet */

    bool cs_valid;
    switch(proto) {
        case PROTO_TCP:
            if(plen < 20)
                return PM_DROP;
            cs_valid = pm.addr.TCPChecksum;
            break;
        case PROTO_UDP:
            if(plen < 8)
                return PM_DROP;
            cs_valid = pm.addr.UDPChecksum;
            break;
        case PROTO_ICMPV6:
            if(plen < 8)
                return PM_DROP;
            /* TODO: error messages (packet too big especially) need translating too */
            if(payload[0] != ICMPV6_ECHO_REQUEST && payload[0] != ICMPV6_ECHO_REPLY)
                return PM_DROP;
            cs_valid = true;
            break;
        default:
            /* TODO: extension headers (fragments) */
            return PM_DROP;
    }

    /* everything that lives where the IPv4 header is about to go */
    u32 removed = cs_sum(0, ipv6->SrcAddr, 16);
    u32 src4 = ipv6->SrcAddr[3];    /* the embedded IPv4 addr is the remote alias */
    u8 tc = (u8)WINDIVERT_IPV6HDR_GET_TRAFFICCLASS(ipv6);
    u8 hop = ipv6->HopLimit;

    auto ipv4 = pm_calc_ipv4_header_pos(ipv6);
    *(u8*)ipv4 = 0x45;              /* version 4, 5 word header */
    ipv4->TOS = tc;
    ipv4->Length = _byteswap_ushort((u16)(plen + 20));
    ipv4->Id = 0;                   /* fine with DF set (RFC 6864) */
    ipv4->FragOff0 = 0;
    WINDIVERT_IPHDR_SET_DF(ipv4, 1);
    ipv4->TTL = hop;
    ipv4->Protocol = proto == PROTO_ICMPV6 ? PROTO_ICMP : proto;
    ipv4->SrcAddr = src4;
    ipv4->DstAddr = dst4;
    cs_ipv4_header(ipv4);

    pm.spbuf = (BYTE*)ipv4;
    pm.spbufsz = plen + 20;
    pm.addr.IPv6 = 0;
    pm.addr.IPChecksum = 1;
    /* inject on the interface that owns the local alias, the strong host model drops it otherwise */
    pm.addr.Network.IfIdx = ifidx;
    pm.addr.Network.SubIfIdx = subifidx;

    u32 added = cs_sum(cs_sum(0, &src4, 2), &dst4, 2);

    switch(proto) {
        case PROTO_TCP: {
            auto tcp = (WINDIVERT_TCPHDR*)payload;
            pm_clamp_mss(tcp, plen, &removed, &added);
            if(!cs_valid)
                return PM_SEND_RECALC;
            tcp->Checksum = cs_update(tcp->Checksum, removed, added);
            pm.addr.TCPChecksum = 1;
            return PM_SEND;
        }
        case PROTO_UDP: {
            if(!cs_valid)
                return PM_SEND_RECALC;
            auto udp = (WINDIVERT_UDPHDR*)payload;
            udp->Checksum = cs_update(udp->Checksum, removed, added);
            if(udp->Checksum == 0)
                udp->Checksum = 0xffff;
            pm.addr.UDPChecksum = 1;
            return PM_SEND;
        }
        case PROTO_ICMPV6: {
            /* drop the pseudo header entirely, ICMPv4 has none */
            auto icmp = (WINDIVERT_ICMPHDR*)payload;
            removed += _byteswap_ushort((u16)plen);
            removed += _byteswap_ushort((u16)PROTO_ICMPV6);
            removed += *(u16*)payload;  /* type | code */
            icmp->Type = icmp->Type == ICMPV6_ECHO_REQUEST ? ICMP_ECHO_REQUEST : ICMP_ECHO_REPLY;
            added = *(u16*)payload;
            icmp->Checksum = cs_update(icmp->Checksum, removed, added);
            return PM_SEND;
        }
    }
    return PM_DROP;
}

WINDIVERT_IPHDR *pm_calc_ipv4_header_pos(WINDIVERT_IPV6HDR *ipv6) {
    /* Calculate where the ipv4 header should start */
    /* IPv6 headers are a fixed size of 40 bytes */
    constexpr u32 ipv4sz = 20;
    constexpr u32 ipv6sz = 40;
    BYTE *pdata = ((BYTE*)ipv6) + ipv6sz;
    return (WINDIVERT_IPHDR*)(pdata - ipv4sz);
}

WINDIVERT_IPV6HDR *pm_calc_ipv6_header_pos(WINDIVERT_IPHDR *ipv4) {
    /* Calculate where the ipv6 header should start */
    /* IPv4 headers are typically 20 bytes, but the size is not fixed */
    constexpr u32 ipv6sz = 40;
    BYTE *pdata = ((BYTE*)ipv4) + (ipv4->HdrLength * 4);  /* HdrLength is in 32-bit words */
    return (WINDIVERT_IPV6HDR*)(pdata - ipv6sz);
}
