module Main (main) where

import Control.Monad (unless)
import Data.Either (isLeft)
import qualified Data.Map.Strict as M
import Registrations
import System.Exit (exitFailure)

right :: Either String a -> a
right = either error id

main :: IO ()
main = do
  let ranges = right (parseRanges "root:.text 0xaca420 0xacaa00\nk7b-a:.timeout 0x44318 0x444e4\nk7b-a:.bank 0xb21000 0xb2288c\ngate 0x43640\n")
      symbols = right (parseSymbols "00aca5dc root xm1_root_callback_witness\n00044318 k7b-a xm1_rtos_scheduler_timeout\n00ae0064 cold-file-service begin_unwind\n00aca64c root begin_unwind\n")
      listText = "# owned\ncyclic-handler dispatch-register-callback xm1_root_callback_witness self tick-open\n"
      listed = right (parseList "root" listText)
      timeouts = right (parseList "k7b-a" "timer-entry timer-insert-a xm1_rtos_scheduler_timeout self tick-masked\ntimer-entry timer-insert-a 0x44318 stock tick-masked\n")
      resolved = right (mapM (resolve symbols) (listed ++ timeouts))
      pairs = zip resolved (map listedUnit (listed ++ timeouts))
      observedAll = observedRegistrations ranges
        [ Observed DispatchRegisterCallback (Just 0xaca5dc) 0xaca560 1
        , Observed TimerInsertA (Just 0x44318) 0xb21854 40, Observed TimerInsertA (Just 0x44318) 0xb21858 2
        , Observed TimerInsertA (Just 0x44318) 0x48a00 7
        , Observed DispatchRegisterCallback (Just 0x69e03c) 0x6b0000 1, Observed SendMessage Nothing 0xae1a1c 3 ]
      cases =
        [ ("a matching list and observation differ nowhere", differences pairs observedAll == [])
        , ("calls from one unit merge into one registration with summed counts"
          , M.lookup (Registration TimerInsertA 0x44318 (Unit "k7b-a")) observedAll == Just 42)
        , ("a registrant outside every owned extent is stock", M.member (Registration TimerInsertA 0x44318 Stock) observedAll)
        , ("a stock target or an unread target is not an owned registration", M.size observedAll == 3)
        , ("a listed registration no route made fails, naming its unit"
          , differences pairs (M.delete (Registration TimerInsertA 0x44318 Stock) observedAll)
              == [Unobserved (Registration TimerInsertA 0x44318 Stock) ["k7b-a"]])
        , ("an observed registration no list holds fails with its count"
          , differences (filter ((/= "root") . snd) pairs) observedAll
              == [Unlisted (Registration DispatchRegisterCallback 0xaca5dc (Unit "root")) 1])
        , ("a row whose kind is not its API's kind is refused"
          , isLeft (parseList "root" "timer-entry dispatch-register-callback xm1_root_callback_witness self tick-open"))
        , ("a name two units define must be qualified"
          , isLeft (mapM (resolve symbols) =<< parseList "root" "task-entry dispatch-create-task begin_unwind self task")
            && fmap (map registrationTarget) (mapM (resolve symbols) =<< parseList "root" "task-entry dispatch-create-task root:begin_unwind self task")
              == Right [0xaca64c])
        ]
  mapM_ (\(name, ok) -> unless ok (putStrLn ("FAIL " ++ name))) cases
  unless (all snd cases) exitFailure
