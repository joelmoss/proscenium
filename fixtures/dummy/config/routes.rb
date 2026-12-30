# frozen_string_literal: true

Rails.application.routes.draw do
  root to: 'bare_pages#home'

  get '/include_assets', to: 'bare_pages#include_assets'
  get '/flyrail', to: 'bare_pages#flyrail'

  resources :users
  # get '/users' => 'users#index'
  # get '/user' => 'users#show'
  get '/events' => 'users#index'

  # Server rendered JavaScript, reachable at a `.rjs` path.
  get '/constants.rjs' => 'rjs#constants'
  get '/boom.rjs' => 'rjs#boom'

  # get '/sideloadpartial', to: 'pages#sideloadpartial'
  # get 'first_component', to: 'pages#first_component'
end
