## Default Permission

Lets the app read the handset's Keystore approver public key and ask
Android to sign an owner-approval challenge after a strong-biometric
prompt. Biometric only; the PIN on the PC is the fallback.

#### This default permission set includes the following:

- `allow-ensure-approver-key`
- `allow-sign-challenge`

## Permission Table

<table>
<tr>
<th>Identifier</th>
<th>Description</th>
</tr>


<tr>
<td>

`biometric-approval:allow-ensure-approver-key`

</td>
<td>

Enables the ensure_approver_key command without any pre-configured scope.

</td>
</tr>

<tr>
<td>

`biometric-approval:deny-ensure-approver-key`

</td>
<td>

Denies the ensure_approver_key command without any pre-configured scope.

</td>
</tr>

<tr>
<td>

`biometric-approval:allow-sign-challenge`

</td>
<td>

Enables the sign_challenge command without any pre-configured scope.

</td>
</tr>

<tr>
<td>

`biometric-approval:deny-sign-challenge`

</td>
<td>

Denies the sign_challenge command without any pre-configured scope.

</td>
</tr>
</table>
