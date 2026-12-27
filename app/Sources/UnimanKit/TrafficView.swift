import Charts
import SwiftUI

struct TrafficView: View {
    let traffic: Traffic
    let session: Amount?
    @State private var inspected: Int?
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let speeds = traffic.speeds
        VStack(alignment: .leading, spacing: 8) {
            legend(speeds)
            chart(speeds)
            totals
        }
    }

    private func legend(_ speeds: [Speed]) -> some View {
        let shown = speeds.first { $0.secondsAgo == inspected } ?? speeds.last
        return HStack(spacing: 12) {
            key(localized("Download"), shown?.download ?? 0, downloadColor)
            key(localized("Upload"), shown?.upload ?? 0, uploadColor)
            Spacer(minLength: 0)
            Text(inspected.map(timeAgo) ?? localized("now")).foregroundStyle(.secondary)
        }
        .font(.caption)
        .monospacedDigit()
        .lineLimit(1)
    }

    private func key(_ name: String, _ speed: Double, _ color: Color) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 4) {
                Capsule().fill(color).frame(width: 10, height: 3)
                Text(name).foregroundStyle(.secondary)
            }
            Text(readableSpeed(speed)).font(.callout)
        }
        .frame(minWidth: 72, alignment: .leading)
    }

    private func chart(_ speeds: [Speed]) -> some View {
        Chart {
            ForEach(speeds) { speed in
                line(speed, localized("Download"), speed.download, downloadColor)
                line(speed, localized("Upload"), speed.upload, uploadColor)
            }
            if let inspected {
                RuleMark(x: .value(localized("Time"), -inspected)).foregroundStyle(.secondary).lineStyle(StrokeStyle(lineWidth: 1))
            }
        }
        .chartLegend(.hidden)
        .chartXScale(domain: -oldest(speeds)...0)
        .chartYScale(domain: 0...highest(speeds))
        .chartXAxis {
            AxisMarks(values: [-3600, -1800, 0].map { max($0, -oldest(speeds)) }) { mark in
                AxisValueLabel(anchor: mark.index == 0 ? .topLeading : mark.index == 2 ? .topTrailing : .top) {
                    Text([localized("1 h ago"), localized("30 min"), localized("now")][mark.index])
                }
            }
        }
        .chartYAxis {
            AxisMarks(values: [0, highest(speeds) / 2, highest(speeds)]) { mark in
                AxisGridLine(stroke: StrokeStyle(lineWidth: 1)).foregroundStyle(Color.primary.opacity(0.1))
                if mark.index > 0 {
                    AxisValueLabel { Text(readableSpeed(mark.as(Double.self) ?? 0)) }
                }
            }
        }
        .chartOverlay { chart in
            GeometryReader { geometry in
                Rectangle().fill(.clear).contentShape(Rectangle()).onContinuousHover { phase in
                    inspected = sample(under: phase, chart, geometry, speeds)
                }
            }
        }
        .frame(height: 90)
        .accessibilityLabel(localized("Speed over the last hour"))
    }

    private func line(_ speed: Speed, _ name: String, _ value: Double, _ color: Color) -> some ChartContent {
        LineMark(
            x: .value(localized("Time"), -speed.secondsAgo), y: .value(localized("Speed"), value),
            series: .value(localized("Direction"), name)
        )
        .foregroundStyle(color)
        .lineStyle(StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
    }

    private func sample(
        under phase: HoverPhase, _ chart: ChartProxy, _ geometry: GeometryProxy, _ speeds: [Speed]
    ) -> Int? {
        guard case .active(let point) = phase else { return nil }
        let left = geometry[chart.plotAreaFrame].minX
        guard let position: Double = chart.value(atX: point.x - left) else { return nil }
        return speeds.map(\.secondsAgo).min { abs(Double($0) + position) < abs(Double($1) + position) }
    }

    private var totals: some View {
        Grid(alignment: .trailing, horizontalSpacing: 14, verticalSpacing: 5) {
            GridRow {
                Text("").gridColumnAlignment(.leading)
                Text(localized("Downloaded")).frame(maxWidth: .infinity, alignment: .trailing)
                Text(localized("Uploaded")).frame(maxWidth: .infinity, alignment: .trailing)
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            if let session { row(localized("Session"), session) }
            row(localized("Today"), traffic.today)
            row(localized("This Month"), traffic.month)
        }
        .font(.callout)
    }

    private func row(_ period: String, _ amount: Amount) -> some View {
        GridRow {
            Text(period).foregroundStyle(.secondary).fixedSize()
            Text(size(amount.received))
            Text(size(amount.sent))
        }
        .monospacedDigit()
    }

    private func size(_ bytes: UInt64) -> String {
        Int64(clamping: bytes).formatted(.byteCount(style: .binary, spellsOutZero: false))
    }

    private func timeAgo(_ seconds: Int) -> String {
        seconds < 60 ? localized("\(seconds) s ago") : localized("\(seconds / 60) min ago")
    }

    private func oldest(_ speeds: [Speed]) -> Int { speeds.first?.secondsAgo ?? 0 }

    private func highest(_ speeds: [Speed]) -> Double {
        roundedUp(speeds.map { max($0.download, $0.upload) }.max() ?? 0)
    }

    private var downloadColor: Color {
        colorScheme == .dark ? Color(red: 0.200, green: 0.549, blue: 0.929) : Color(red: 0.145, green: 0.490, blue: 0.878)
    }

    private var uploadColor: Color {
        colorScheme == .dark ? Color(red: 0.906, green: 0.400, blue: 0.141) : Color(red: 0.957, green: 0.447, blue: 0.188)
    }
}

func roundedUp(_ speed: Double) -> Double {
    let atLeast = max(speed, 100_000)
    let magnitude = pow(10, floor(log10(atLeast)))
    return [1, 2, 4, 6, 8, 10].map { $0 * magnitude }.first { $0 >= atLeast } ?? atLeast
}
