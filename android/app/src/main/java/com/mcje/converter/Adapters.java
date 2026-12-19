package com.mcje.converter;

import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.mcje.converter.Models.Detection;
import com.mcje.converter.Models.ModEntry;

import java.util.List;

/** RecyclerView 适配器。 */
public final class Adapters {

    public interface RemoveListener {
        void onRemove(int position);
    }

    private Adapters() {
    }

    static final class ModVH extends RecyclerView.ViewHolder {
        final TextView name;
        final TextView sub;
        final TextView remove;

        ModVH(View v) {
            super(v);
            name = v.findViewById(R.id.modName);
            sub = v.findViewById(R.id.modSub);
            remove = v.findViewById(R.id.modRemove);
        }
    }

    public static final class ModAdapter extends RecyclerView.Adapter<ModVH> {

        private final List<ModEntry> data;
        private final RemoveListener listener;

        public ModAdapter(List<ModEntry> data, RemoveListener listener) {
            this.data = data;
            this.listener = listener;
        }

        @Override
        public ModVH onCreateViewHolder(ViewGroup parent, int viewType) {
            View v = LayoutInflater.from(parent.getContext()).inflate(R.layout.row_mod, parent, false);
            return new ModVH(v);
        }

        @Override
        public void onBindViewHolder(ModVH holder, int position) {
            final int pos = holder.getBindingAdapterPosition();
            if (pos == RecyclerView.NO_POSITION) {
                return;
            }
            ModEntry entry = data.get(pos);
            holder.name.setText(entry.display);
            holder.sub.setText(entry.fileName + " · " + entry.subtitle());
            holder.remove.setOnClickListener(v -> listener.onRemove(pos));
        }

        @Override
        public int getItemCount() {
            return data.size();
        }
    }

    static final class ResultVH extends RecyclerView.ViewHolder {
        final TextView title;
        final TextView badge;
        final TextView reason;

        ResultVH(View v) {
            super(v);
            title = v.findViewById(R.id.resultTitle);
            badge = v.findViewById(R.id.resultBadge);
            reason = v.findViewById(R.id.resultReason);
        }
    }

    public static final class ResultAdapter extends RecyclerView.Adapter<ResultVH> {

        private final List<Detection> data;
        private final boolean okSection;

        public ResultAdapter(List<Detection> data, boolean okSection) {
            this.data = data;
            this.okSection = okSection;
        }

        @Override
        public ResultVH onCreateViewHolder(ViewGroup parent, int viewType) {
            View v = LayoutInflater.from(parent.getContext()).inflate(R.layout.row_result, parent, false);
            return new ResultVH(v);
        }

        @Override
        public void onBindViewHolder(ResultVH holder, int position) {
            Detection d = data.get(position);
            String prefix = okSection ? "✔ " : "✘ ";
            String loader = d.sourceLoader.isEmpty() ? "" : d.sourceLoader + " ";
            holder.title.setText(prefix + loader + d.display);
            holder.title.setTextColor(holder.itemView.getContext().getColor(
                    okSection ? R.color.text : R.color.text));
            if (d.plan != null) {
                holder.badge.setVisibility(View.VISIBLE);
                holder.badge.setText("→ " + d.plan.versionNumber + " · " + d.plan.provider);
                holder.badge.setTextColor(holder.itemView.getContext().getColor(R.color.ok));
            } else {
                holder.badge.setVisibility(View.GONE);
            }
            if (!okSection && d.failReason != null) {
                holder.reason.setVisibility(View.VISIBLE);
                holder.reason.setText(d.failReason);
            } else {
                holder.reason.setVisibility(View.GONE);
            }
        }

        @Override
        public int getItemCount() {
            return data.size();
        }
    }
}
