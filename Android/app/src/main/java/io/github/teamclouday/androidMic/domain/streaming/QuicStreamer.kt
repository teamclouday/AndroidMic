
package io.github.teamclouday.androidMic.domain.streaming

import Message.Messages
import android.os.Messenger
import android.util.Log
import com.google.protobuf.ByteString
import computer.iroh.Connection
import computer.iroh.Endpoint
import computer.iroh.EndpointAddr
import computer.iroh.EndpointId
import computer.iroh.EndpointOptions
import computer.iroh.presetN0
import io.github.teamclouday.androidMic.domain.service.AudioPacket
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.util.concurrent.atomic.AtomicInteger
import kotlin.time.Duration.Companion.milliseconds

private const val TAG = "QuicStreamer"

private const val ALPN = "my-audio-stream/1"
private const val HANDSHAKE_TIMEOUT = 1500L

class QuicStreamer(
    private val scope: CoroutineScope,
    private val endpointId: String,
    private val relayUrl: String?,
    private val directAddresses: List<String>
) : Streamer {

    private var endpoint: Endpoint? = null
    private var connection: Connection? = null

    private var streamJob: Job? = null

    private val sequenceIdx = AtomicInteger(0)

    /**
     * Create an Iroh endpoint.
     */
    private suspend fun createEndpoint(): Endpoint {
        return Endpoint.bind(
            EndpointOptions(
                preset = presetN0(),
                alpns = listOf(ALPN.toByteArray())
            )
        )
    }

    /**
     * Build the remote endpoint address from the server information.
     */
    private fun createServerAddress(): EndpointAddr {
        val id = EndpointId.fromString(endpointId)

        return EndpointAddr(
            id,
            relayUrl,
            directAddresses
        )
    }

    /**
     * Connect and perform the application handshake.
     *
     * The server responds with CHECK_2 as a raw QUIC datagram.
     */
    override fun connect(): Boolean = runBlocking(Dispatchers.IO) {
        try {
            // Create the local endpoint.
            val localEndpoint = endpoint ?: createEndpoint().also {
                endpoint = it
            }

            val remoteAddress = createServerAddress()

            remoteAddress.use { remoteAddress ->
                // Establish the QUIC connection.
                val conn = localEndpoint.connect(
                    remoteAddress,
                    ALPN.toByteArray()
                )

                connection = conn

                // Send the protobuf Connect message.
                // QUIC datagrams preserve message boundaries:
                // NO 4-byte length prefix!
                val message = Messages.MessageWrapper.newBuilder()
                    .setConnect(
                        Messages.ConnectMessage.newBuilder()
                            .build()
                    )
                    .build()

                conn.sendDatagram(message.toByteArray())

                // Wait for the handshake response.
                val response = withTimeout(HANDSHAKE_TIMEOUT.milliseconds) {
                    conn.readDatagram()
                }

                val success = response.contentEquals(
                    CHECK_2.toByteArray()
                )

                if (!success) {
                    Log.e(TAG, "Invalid handshake response")
                    conn.close()
                    connection = null
                }

                sequenceIdx.set(0)

                success
            }
        } catch (e: Exception) {
            Log.e(TAG, "Connection failed: ${e.message}", e)

            connection?.close()
            connection = null

            false
        }
    }

    override fun disconnect(): Boolean {
        streamJob?.cancel()
        streamJob = null

        connection?.close()
        connection = null

        sequenceIdx.set(0)

        Log.d(TAG, "disconnect: complete")

        return true
    }

    override fun shutdown() {
        disconnect()

        val oldEndpoint = endpoint
        endpoint = null

        if (oldEndpoint != null) {
            scope.launch(Dispatchers.IO) {
                try {
                    oldEndpoint.shutdown()
                } catch (e: Exception) {
                    Log.e(TAG, "Endpoint shutdown failed", e)
                }
            }
        }
    }

    override fun start(
        audioStream: Flow<AudioPacket>,
        tx: Messenger
    ) {
        streamJob?.cancel()

        val conn = connection ?: run {
            Log.e(TAG, "Cannot start: not connected")
            return
        }

        streamJob = scope.launch(Dispatchers.IO) {
            try {
                audioStream.collect { data ->
                    try {
                        val message = Messages.MessageWrapper.newBuilder()
                            .setAudioPacket(
                                Messages.AudioPacketMessageOrdered.newBuilder()
                                    .setSequenceNumber(sequenceIdx.getAndIncrement())
                                    .setAudioPacket(
                                        Messages.AudioPacketMessage.newBuilder()
                                            .setBuffer(
                                                ByteString.copyFrom(data.buffer)
                                            )
                                            .setSampleRate(data.sampleRate)
                                            .setAudioFormat(data.audioFormat)
                                            .setChannelCount(data.channelCount)
                                    )
                                    .build()
                            )
                            .build()

                        // Send the serialized protobuf directly.
                        // No UDP length prefix.
                        val bytes = message.toByteArray()

                        val maxSize = conn.maxDatagramSize()

                        if (maxSize != null &&
                            bytes.size.toULong() > maxSize
                        ) {
                            Log.w(
                                TAG,
                                "Audio packet too large: ${bytes.size} bytes, " +
                                        "maximum: $maxSize"
                            )
                            return@collect
                        }

                        conn.sendDatagram(bytes)

                    } catch (e: Exception) {
                        Log.e(TAG, "Audio packet send failed: ${e.message}")
                    }
                }
            } catch (e: Exception) {
                Log.e(TAG, "Audio stream failed: ${e.message}", e)
            }
        }
    }

    override fun getInfo(): String {
        return "Iroh: ${endpointId.take(12)}..."
    }

    override fun isAlive(): Boolean {
        return connection?.closeReason() == null &&
                connection != null
    }
}
