import 'dart:async';

import 'package:bloc/bloc.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/models/models.dart';
import 'package:freezed_annotation/freezed_annotation.dart';

part 'torrents_event.dart';
part 'torrents_state.dart';
part 'torrents_bloc.freezed.dart';

class TorrentsBloc extends Bloc<TorrentsEvent, TorrentsState> {
  final HydroxyBackend backend;
  Timer? _pollingTimer;
  bool _isFetching = false;

  TorrentsBloc({required this.backend}) : super(_Initial()) {
    on<_Fetch>(_fetchTorrents);

    // start polling
    _startPolling();
  }

  Future<void> _fetchTorrents(_Fetch event, Emitter<TorrentsState> emit) async {
    if (!backend.isReady || _isFetching) {
      return;
    }

    _isFetching = true;
    if (state is! _Loaded) {
      emit(_Loading());
    }

    try {
      final torrentsData = await backend.getTorrents();
      emit(_Loaded(torrents: torrentsData));
    } catch (e) {
      print("TorrentsBloc fetch error: ${backend.formatError(e)}");
    } finally {
      _isFetching = false;
    }
  }

  void _startPolling() {
    _pollingTimer = Timer.periodic(const Duration(seconds: 2), (timer) {
      if (!_isFetching) {
        add(const TorrentsEvent.fetch());
      }
    });
  }

  @override
  Future<void> close() {
    _pollingTimer?.cancel();
    return super.close();
  }
}
