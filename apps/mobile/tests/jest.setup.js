// Reanimated and Worklets run without their native part under Jest.
jest.mock("react-native-worklets", () => require("react-native-worklets/lib/module/mock"));
require("react-native-reanimated").setUpTests();
jest.mock("@react-native-community/netinfo", () => ({ addEventListener: jest.fn(() => () => {}) }));
jest.mock("expo-haptics", () => ({ selectionAsync: jest.fn(), impactAsync: jest.fn(), ImpactFeedbackStyle: { Light: "light" } }));
jest.mock("react-native-webview", () => ({ WebView: () => null }));
