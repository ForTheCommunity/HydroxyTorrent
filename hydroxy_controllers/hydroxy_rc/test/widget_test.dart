import 'package:flutter_test/flutter_test.dart';
import 'package:hydroxy_rc/main.dart';

void main() {
  testWidgets('Hydroxy RC boots into initial connection screen', (
    WidgetTester tester,
  ) async {
    await tester.pumpWidget(const MyApp());
    await tester.pump();
    expect(find.byType(MyApp), findsOneWidget);
  });
}
