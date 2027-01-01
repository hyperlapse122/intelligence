import unittest

from apple_destination import simulator

PHONE = "12345678-1234-1234-1234-123456789abc"
PAD = "ABCDEFAB-1234-1234-1234-123456789ABC"
AVAILABLE = 'Available destinations for the "IntelligenceApple" scheme:\n'


class DestinationTests(unittest.TestCase):
    def test_prefers_phone_with_reordered_fields_and_spaces(self):
        output = (
            AVAILABLE
            + f"""
        {{ platform:iOS Simulator, id:{PAD}, OS:18.2, name:iPad Air }}
        {{ name: iPhone 16, platform: iOS Simulator, arch: arm64, id: {PHONE} }}
        """
        )
        self.assertEqual(simulator(output), PHONE)

    def test_accepts_ipad_only(self):
        output = AVAILABLE + f"{{ platform:iOS Simulator, id:{PAD}, name:iPad Air }}"
        self.assertEqual(simulator(output), PAD)

    def test_no_eligible_simulator(self):
        output = (
            AVAILABLE
            + f"""
        {{ platform:iOS Simulator, id:dvtdevice-placeholder, name:Any iOS Simulator Device }}
        {{ platform:iOS, id:{PHONE}, name:iPhone }}
        Ineligible destinations for the "IntelligenceApple" scheme:
        {{ platform:iOS Simulator, id:{PAD}, name:iPad Air }}
        """
        )
        self.assertIsNone(simulator(output))

    def test_xcode_27_compatible_destinations(self):
        output = f"""
        Destinations compatible with the "IntelligenceApple" scheme:
            {{ platform:macOS, arch:arm64, id:other, name:My Mac }}
            {{ platform:iOS Simulator, arch:arm64, id:{PHONE}, OS:27.2, name:iPhone Duo }}
        Destinations incompatible with the "IntelligenceApple" scheme:
            {{ platform:iOS Simulator, id:{PAD}, name:iPhone 17 }}
        """
        self.assertEqual(simulator(output), PHONE)
