package io.github.teamclouday.androidMic.ui.home.dialog


import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.teamclouday.androidMic.R
import io.github.teamclouday.androidMic.ui.MainViewModel
import io.github.teamclouday.androidMic.ui.components.ManagerButton
import io.github.teamclouday.androidMic.ui.components.ManagerOutlinedTextField

@Composable
fun DialogEndpointId(vm: MainViewModel, expanded: MutableState<Boolean>) {

    val tempEndpointId = rememberSaveable {
        mutableStateOf(vm.prefs.endpointId.getBlocking())
    }

    BaseDialog(
        expanded,
    ) {
        Column(
            horizontalAlignment = Alignment.End
        ) {
            // reset button
            ManagerButton(
                onClick = {
                    tempEndpointId.value = "";
                },
                text = stringResource(id = R.string.reset),
                modifier = Modifier.padding(end = 10.dp),
            )

            DialogSpacer()
            Column(
                horizontalAlignment = Alignment.CenterHorizontally
            ) {


                ManagerOutlinedTextField(tempEndpointId, R.string.dialog_endpoint_id)

                Spacer(modifier = Modifier.height(20.dp))

                // save Button
                ManagerButton(
                    onClick = {
                        vm.setEndpointId(tempEndpointId.value)
                        expanded.value = false
                    },
                    text = stringResource(id = R.string.save),
                    modifier = Modifier.fillMaxWidth(0.6f)
                )

                Spacer(modifier = Modifier.height(10.dp))

                // cancel Button
                ManagerButton(
                    onClick = {
                        expanded.value = false
                    },
                    text = stringResource(id = R.string.cancel),
                    modifier = Modifier.fillMaxWidth(0.6f)
                )
            }
        }
    }
}
