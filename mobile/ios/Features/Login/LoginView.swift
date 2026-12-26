import SwiftUI
import UIKit

/// 登录页：服务器、邮箱、密码；非空校验；回车按服务器 → 邮箱 → 密码 → 提交跳转。
struct LoginView: View {
    let message: String?
    var busy = false

    @Environment(AppModel.self) private var model
    @State private var host = ""
    @State private var email = ""
    @State private var password = ""
    @State private var validation: String?
    @FocusState private var focus: Field?

    private enum Field { case host, email, password }

    var body: some View {
        NavigationStack {
            Form {
                if let message {
                    Section {
                        Label(message, systemImage: "exclamationmark.circle")
                            .foregroundStyle(.secondary)
                    }
                }
                Section {
                    TextField("服务器", text: $host, prompt: Text("https://note.example.com"))
                        .accessibilityIdentifier("login.host")
                        .textContentType(.URL)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .focused($focus, equals: .host)
                        .submitLabel(.next)
                        .onSubmit { focus = .email }
                    TextField("邮箱", text: $email)
                        .accessibilityIdentifier("login.email")
                        .textContentType(.username)
                        .keyboardType(.emailAddress)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .focused($focus, equals: .email)
                        .submitLabel(.next)
                        .onSubmit { focus = .password }
                    SecureField("密码", text: $password)
                        .accessibilityIdentifier("login.password")
                        .textContentType(.password)
                        .focused($focus, equals: .password)
                        .submitLabel(.go)
                        .onSubmit { submit() }
                }
                Section {
                    if let validation {
                        Text(validation).font(.footnote).foregroundStyle(.red)
                    }
                    Button {
                        submit()
                    } label: {
                        HStack {
                            Spacer()
                            if busy { ProgressView().controlSize(.small); Text("登录中…") } else { Text("登录") }
                            Spacer()
                        }
                        .accessibilityIdentifier("login.submit")
                    }
                    .disabled(busy)
                }
            }
            .navigationTitle("登录 Leanote")
            .navigationBarTitleDisplayMode(.inline)
        }
    }

    private func submit() {
        guard !busy else { return }
        guard let normalized = ApiClient.normalizeHost(host), !normalized.isEmpty else {
            validation = "请填写服务器地址"
            return
        }
        guard !email.trimmingCharacters(in: .whitespaces).isEmpty, !password.isEmpty else {
            validation = "请填写邮箱和密码"
            return
        }
        validation = nil
        Task { await model.login(host: host, email: email, password: password) }
    }
}
